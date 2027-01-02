#include <assert.h>
#include <stdio.h>
#include <string.h>

#include "board.h"
#include "led_fx.h"
#include "usb_switch.h"

static uint32_t ticks;
static unsigned irq_depth;

static bool pin_mst_pwr;
static bool pin_slv_pwr;
static bool pin_data_sel;
static bool pin_data_oe; /* true = OE# low (enabled), false = OE# high (Hi-Z) */
static bool pin_slv_vbus;

static unsigned led_switch_calls;
static uint8_t led_last_switch_mode;
static unsigned led_error_calls;

uint32_t board_ticks(void)
{
    return ticks;
}

void SYS_DisableAllIrq(uint32_t *state)
{
    *state = irq_depth++;
}

void SYS_RecoverIrq(uint32_t state)
{
    assert(irq_depth == state + 1);
    irq_depth = state;
}

void board_per_usb_set_mst_pwr(bool on)
{
    assert(irq_depth == 0);
    pin_mst_pwr = on;
    /* Invariant 1: PA4 and PA5 must NEVER both be high at any instant. */
    assert(!(pin_mst_pwr && pin_slv_pwr));
}

void board_per_usb_set_slv_pwr(bool on)
{
    assert(irq_depth == 0);
    pin_slv_pwr = on;
    /* Invariant 1: PA4 and PA5 must NEVER both be high at any instant. */
    assert(!(pin_mst_pwr && pin_slv_pwr));
}

void board_per_usb_set_data_sel(bool slave)
{
    assert(irq_depth == 0);
    /* Invariant 2: PA14 must never change while PA15 (OE#) is low (enabled). */
    assert(!pin_data_oe);
    pin_data_sel = slave;
}

void board_per_usb_set_data_oe(bool enable)
{
    assert(irq_depth == 0);
    pin_data_oe = enable;
}

bool board_per_usb_slv_vbus_raw(void)
{
    return pin_slv_vbus;
}

void led_fx_on_usb_switch(uint8_t mode)
{
    ++led_switch_calls;
    led_last_switch_mode = mode;
}

void led_fx_on_usb_switch_error(void)
{
    ++led_error_calls;
}

static void step_ms(unsigned ms)
{
    for (unsigned i = 0; i < ms; ++i) {
        ticks += BOARD_TICKS_PER_MS;
        usb_switch_poll();
        assert(!(pin_mst_pwr && pin_slv_pwr));
    }
}

static void reset_sim(uint32_t start_ticks, bool slv_vbus)
{
    ticks = start_ticks;
    irq_depth = 0;
    pin_mst_pwr = false;
    pin_slv_pwr = false;
    pin_data_sel = false;
    pin_data_oe = false;
    pin_slv_vbus = slv_vbus;
    led_switch_calls = 0;
    led_last_switch_mode = 0xFF;
    led_error_calls = 0;
    usb_switch_init();
}

static void boot_to_idle(uint32_t start_ticks, bool slv_vbus)
{
    uint8_t reply[KVM_COMMAND_REPORT_SIZE];
    reset_sim(start_ticks, slv_vbus);
    step_ms(20 + 30 + 350);
    (void)usb_switch_take_reply(reply);
    assert(pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && pin_data_oe);
}

static void test_boot_sequence(void)
{
    uint8_t reply[KVM_COMMAND_REPORT_SIZE];
    reset_sim(0, true);

    /* Safe isolated state right after init. */
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && !pin_data_oe);

    /* During BOOT_WAIT (<20ms): still isolated. */
    step_ms(19);
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_oe);

    /* At 20ms: Master power turns on, data still Hi-Z (T3). */
    step_ms(1);
    assert(pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && !pin_data_oe);

    /* During T3 (<30ms): data still Hi-Z. */
    step_ms(29);
    assert(pin_mst_pwr && !pin_data_oe);

    /* At 20+30ms: data connects, enters COOLDOWN_T4, pushes completion frame. */
    step_ms(1);
    assert(pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && pin_data_oe);
    assert(led_switch_calls == 0); /* Boot auto-connect does not override startup rainbow. */
    assert(usb_switch_take_reply(reply));
    assert(reply[0] == 6 && reply[2] == 3);
    assert(reply[3] == 1 && reply[4] == 0 && reply[5] == 0 && reply[6] == USB_SWITCH_HW_REV);
    assert((reply[7] & USB_SWITCH_FLAG_MST_PWR) != 0);
    assert((reply[7] & USB_SWITCH_FLAG_SLV_PWR) == 0);
    assert((reply[7] & USB_SWITCH_FLAG_SLV_VBUS) != 0);
    assert((reply[7] & USB_SWITCH_FLAG_BUSY) == 0);
    assert((reply[7] & USB_SWITCH_FLAG_COOLDOWN) != 0);
    assert((reply[8] & 0x03U) == USB_SWITCH_CONTROLLER);
    assert(((reply[8] >> 2) & 0x07U) == USB_SWITCH_PHASE_COOLDOWN_T4);
    assert(((reply[8] >> 5) & 0x07U) == 1U);
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_OK);
    assert(((reply[9] >> 4) & 0x0FU) == 1U);

    /* During cooldown (<350ms): requests rejected with ERR_BUSY. */
    step_ms(349);
    assert(!usb_switch_take_reply(reply));

    /* At +350ms: exits cooldown and pushes IDLE frame. */
    step_ms(1);
    assert(usb_switch_take_reply(reply));
    assert((reply[7] & USB_SWITCH_FLAG_COOLDOWN) == 0);
    assert(((reply[8] >> 2) & 0x07U) == USB_SWITCH_PHASE_IDLE);
}

static void test_cold_switch_sequences(void)
{
    uint8_t reply[KVM_COMMAND_REPORT_SIZE];
    boot_to_idle(0, true);

    /* Master -> Slave (T1=10ms, T2=200ms, T3=30ms => 240ms total). */
    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(1);
    assert(!pin_data_oe && pin_mst_pwr && !pin_slv_pwr);
    assert(usb_switch_take_reply(reply));
    assert((reply[7] & USB_SWITCH_FLAG_BUSY) != 0);
    assert((reply[8] & 0x03U) == USB_SWITCH_CONTROLLED);
    assert(((reply[8] >> 2) & 0x07U) == USB_SWITCH_PHASE_DATA_OFF_T1);

    /* Finish T1 (10ms): both power rails off, PA14 pre-selected to Slave while OE# high. */
    step_ms(9);
    assert(!pin_data_oe && pin_mst_pwr);
    step_ms(1);
    assert(!pin_data_oe && !pin_mst_pwr && !pin_slv_pwr && pin_data_sel);

    /* Hold power off for full T2 (200ms). */
    step_ms(199);
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_oe);
    step_ms(1);
    assert(!pin_mst_pwr && pin_slv_pwr && pin_data_sel && !pin_data_oe);

    /* Hold data off for T3 (30ms), then connect data. */
    step_ms(29);
    assert(pin_slv_pwr && !pin_data_oe);
    step_ms(1);
    assert(!pin_mst_pwr && pin_slv_pwr && pin_data_sel && pin_data_oe);
    assert(led_switch_calls == 1 && led_last_switch_mode == USB_SWITCH_CONTROLLED);
    assert(usb_switch_take_reply(reply));
    assert(reply[3] == 1 && reply[4] == 1 && reply[5] == 0 && reply[6] == 2);
    assert((reply[7] & USB_SWITCH_FLAG_BUSY) == 0);
    assert((reply[7] & USB_SWITCH_FLAG_COOLDOWN) != 0);
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_OK);

    /* Wait cooldown out, then test idempotent Slave -> Slave request. */
    step_ms(350);
    assert(usb_switch_take_reply(reply));
    const unsigned calls_before = led_switch_calls;
    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(1);
    assert(pin_slv_pwr && pin_data_oe && led_switch_calls == calls_before);
    assert(usb_switch_take_reply(reply));
    assert((reply[7] & (USB_SWITCH_FLAG_BUSY | USB_SWITCH_FLAG_COOLDOWN)) == 0);

    /* Slave -> Disconnected (T1=10ms -> power off -> IDLE). */
    usb_switch_request(USB_SWITCH_DISCONNECTED);
    step_ms(1);
    assert(!pin_data_oe && pin_slv_pwr);
    assert(usb_switch_take_reply(reply));
    step_ms(10);
    assert(!pin_data_oe && !pin_mst_pwr && !pin_slv_pwr && !pin_data_sel);
    assert(led_switch_calls == calls_before + 1 && led_last_switch_mode == USB_SWITCH_DISCONNECTED);
    assert(usb_switch_take_reply(reply));
    assert(reply[3] == 0 && reply[5] == 1);
    assert(((reply[8] >> 2) & 0x07U) == USB_SWITCH_PHASE_IDLE);

    /* Quick Disconnected -> Master after only 50ms must finish remaining 150ms of T2! */
    step_ms(50);
    usb_switch_request(USB_SWITCH_CONTROLLER);
    step_ms(1);
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_oe);
    assert(usb_switch_take_reply(reply));
    assert(((reply[8] >> 2) & 0x07U) == USB_SWITCH_PHASE_POWER_OFF_T2);

    /* 148ms later: still discharging (50 + 1 + 148 = 199ms since power off). */
    step_ms(148);
    assert(!pin_mst_pwr && !pin_data_oe);
    /* 1ms later (200ms since power off): Master power turns on for T3. */
    step_ms(1);
    assert(pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && !pin_data_oe);
    step_ms(30);
    assert(pin_mst_pwr && pin_data_oe);
    assert(led_last_switch_mode == USB_SWITCH_CONTROLLER);
}

static void test_no_slave_vbus_rejection(void)
{
    uint8_t reply[KVM_COMMAND_REPORT_SIZE];
    boot_to_idle(0, false);

    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(1);

    /* Must stay on Master without interrupting power or data! */
    assert(pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && pin_data_oe);
    assert(led_error_calls == 1);
    assert(usb_switch_take_reply(reply));
    assert((reply[7] & USB_SWITCH_FLAG_SLV_VBUS) == 0);
    assert((reply[7] & USB_SWITCH_FLAG_BUSY) == 0);
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_NO_SLAVE_VBUS);
    assert(((reply[9] >> 4) & 0x0FU) == 2U);
}

static void test_vbus_loss_mid_switch_and_runtime(void)
{
    uint8_t reply[KVM_COMMAND_REPORT_SIZE];

    /* Case 1: SLV_VBUS drops during T2 -> abort into safe disconnect. */
    boot_to_idle(0, true);
    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(12); /* Now inside T2 */
    (void)usb_switch_take_reply(reply);
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_oe);

    pin_slv_vbus = false;
    step_ms(25); /* Debounced loss -> immediate abort */
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && !pin_data_oe);
    assert(led_error_calls == 1);
    assert(usb_switch_take_reply(reply));
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_SLV_VBUS_LOST);
    assert(((reply[8] >> 2) & 0x07U) == USB_SWITCH_PHASE_IDLE);

    /* Case 2: SLV_VBUS drops during T3 (after PA5 already turned on) -> abort immediately. */
    boot_to_idle(0, true);
    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(1 + 10 + 200); /* Entered T3, PA5=1 */
    (void)usb_switch_take_reply(reply);
    assert(pin_slv_pwr && !pin_data_oe);

    pin_slv_vbus = false;
    step_ms(25);
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && !pin_data_oe);
    assert(led_error_calls == 1);
    assert(usb_switch_take_reply(reply));
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_SLV_VBUS_LOST);

    /* Case 3: Runtime on Slave: 10ms glitch ignored, 20ms drop -> immediate safe disconnect. */
    boot_to_idle(0, true);
    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(1 + 10 + 200 + 30 + 350);
    (void)usb_switch_take_reply(reply);
    assert(pin_slv_pwr && pin_data_oe);

    /* 10ms glitch must NOT trip protection. */
    pin_slv_vbus = false;
    step_ms(10);
    pin_slv_vbus = true;
    step_ms(15);
    assert(pin_slv_pwr && pin_data_oe && led_error_calls == 0);

    /* Sustained 20ms loss MUST disconnect immediately. */
    pin_slv_vbus = false;
    step_ms(15);
    assert(pin_slv_pwr && pin_data_oe); /* Not yet 20ms (only 3 samples). */
    step_ms(5);
    assert(!pin_mst_pwr && !pin_slv_pwr && !pin_data_sel && !pin_data_oe);
    assert(led_error_calls == 1);
    assert(usb_switch_take_reply(reply));
    assert((reply[7] & USB_SWITCH_FLAG_SLV_VBUS) == 0);
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_SLV_VBUS_LOST);
}

static void test_cooldown_rejection_and_tick_wrap(void)
{
    uint8_t reply[KVM_COMMAND_REPORT_SIZE];

    /* Start near UINT32_MAX - 100ms to exercise 32-bit SysTick wrap across every phase. */
    const uint32_t near_wrap = UINT32_MAX - 100U * BOARD_TICKS_PER_MS;
    reset_sim(near_wrap, true);

    /* Boot completes cleanly across wrap (20 + 30 = 50ms, then cooldown spans wrap). */
    step_ms(50);
    assert(pin_mst_pwr && pin_data_oe);
    assert(usb_switch_take_reply(reply));
    assert((reply[7] & USB_SWITCH_FLAG_COOLDOWN) != 0);

    /* Request during cooldown returns ERR_BUSY and triggers error LED. */
    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(1);
    assert(pin_mst_pwr && pin_data_oe);
    assert(led_error_calls == 1);
    assert(usb_switch_take_reply(reply));
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_BUSY);

    /* Finish cooldown across 32-bit wrap. */
    step_ms(349);
    assert(usb_switch_take_reply(reply));
    assert((reply[7] & USB_SWITCH_FLAG_COOLDOWN) == 0);

    /* Now switch to Slave across another wrap boundary. */
    ticks = UINT32_MAX - 50U * BOARD_TICKS_PER_MS;
    usb_switch_request(USB_SWITCH_CONTROLLED);
    step_ms(1 + 10 + 200 + 30);
    assert(!pin_mst_pwr && pin_slv_pwr && pin_data_sel && pin_data_oe);
    assert(usb_switch_take_reply(reply));
    assert((reply[9] & 0x0FU) == USB_SWITCH_ERR_OK);
}

int main(void)
{
    test_boot_sequence();
    test_cold_switch_sequences();
    test_no_slave_vbus_rejection();
    test_vbus_loss_mid_switch_and_runtime();
    test_cooldown_rejection_and_tick_wrap();
    puts("USB switch FSM: all tests passed");
    return 0;
}
