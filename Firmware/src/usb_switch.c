#include <stdio.h>
#include <string.h>

#include "CH58x_common.h"
#include "board.h"
#include "led_fx.h"
#include "usb_switch.h"

#if KVM_BOARD_REV == 2 && defined(KVM_USB_CONTROLLER_PORT) && KVM_USB_CONTROLLER_PORT != 2
#error "Board2 requires KVM_USB_CONTROLLER_PORT=2 (USB2=controller, USB1=controlled)"
#endif

#define CMD_USB_SWITCH_CODE 6U

/* Staged by USB ISR, consumed in main loop. */
static volatile bool pending_req_valid;
static volatile uint8_t pending_req_mode;
static volatile bool reply_pending;

#if KVM_BOARD_REV == 2

#define BOOT_STABILIZE_MS 20U
#define T1_DATA_OFF_MS 10U
#define T2_POWER_OFF_MS 200U
#define T3_POWER_ON_MS 30U
#define T4_COOLDOWN_MS 350U
#define SLV_VBUS_SAMPLE_MS 5U
#define SLV_VBUS_DEBOUNCE_COUNT 4U
#define T2_PRESET_200MS 1U

#define BOOT_STABILIZE_TICKS (BOOT_STABILIZE_MS * BOARD_TICKS_PER_MS)
#define T1_DATA_OFF_TICKS (T1_DATA_OFF_MS * BOARD_TICKS_PER_MS)
#define T2_POWER_OFF_TICKS (T2_POWER_OFF_MS * BOARD_TICKS_PER_MS)
#define T3_POWER_ON_TICKS (T3_POWER_ON_MS * BOARD_TICKS_PER_MS)
#define T4_COOLDOWN_TICKS (T4_COOLDOWN_MS * BOARD_TICKS_PER_MS)
#define SLV_VBUS_SAMPLE_TICKS (SLV_VBUS_SAMPLE_MS * BOARD_TICKS_PER_MS)

static bool hw_mst_pwr;
static bool hw_slv_pwr;
static bool hw_data_sel; /* false=Master 1D (PA14=0), true=Slave 2D (PA14=1) */
static bool hw_data_oe;  /* true=enabled (PA15=0), false=Hi-Z (PA15=1) */

static UsbSwitchPhase phase;
static uint32_t phase_start_tick;
static uint32_t phase_duration_ticks;

static uint8_t current_mode;
static uint8_t target_mode;
static bool boot_completed;

static uint32_t last_power_off_tick;
static bool power_off_recorded;

static bool slv_vbus_present;
static uint8_t slv_vbus_sample_count;
static uint32_t slv_vbus_sample_tick;

static UsbSwitchError last_error;
static uint8_t event_seq;

static void hw_set_data_oe(bool enable)
{
    hw_data_oe = enable;
    board_per_usb_set_data_oe(enable);
}

static void hw_set_data_sel(bool slave)
{
    /* Invariant 2: PA14 must never change while PA15 (OE#) is low (enabled). */
    if (hw_data_oe) {
        hw_set_data_oe(false);
    }
    hw_data_sel = slave;
    board_per_usb_set_data_sel(slave);
}

static void hw_set_power(bool mst, bool slv)
{
    /* Invariant 1: PA4 and PA5 must NEVER both be high at any instant. */
    if (mst && slv) {
        mst = false;
        slv = false;
    }
    if (!mst) {
        hw_mst_pwr = false;
        board_per_usb_set_mst_pwr(false);
    }
    if (!slv) {
        hw_slv_pwr = false;
        board_per_usb_set_slv_pwr(false);
    }
    if (mst) {
        hw_mst_pwr = true;
        board_per_usb_set_mst_pwr(true);
    }
    if (slv) {
        hw_slv_pwr = true;
        board_per_usb_set_slv_pwr(true);
    }
}

static void hw_safe_disconnect(void)
{
    hw_set_data_oe(false);
    hw_set_power(false, false);
    hw_set_data_sel(false);
}

static void bump_event_seq(void)
{
    event_seq = (uint8_t)((event_seq + 1U) & 0x0FU);
}

static void abort_slave_power_loss(uint32_t now)
{
    const bool had_power = hw_mst_pwr || hw_slv_pwr;
    hw_safe_disconnect();
    if (had_power) {
        last_power_off_tick = now;
        power_off_recorded = true;
    }
    current_mode = USB_SWITCH_DISCONNECTED;
    target_mode = USB_SWITCH_DISCONNECTED;
    phase = USB_SWITCH_PHASE_IDLE;
    last_error = USB_SWITCH_ERR_SLV_VBUS_LOST;
    bump_event_seq();
    led_fx_on_usb_switch_error();
    reply_pending = true;
    printf("USB SWITCH: SLV_VBUS lost -> safe disconnect\r\n");
}

static void poll_slv_vbus(uint32_t now)
{
    if ((uint32_t)(now - slv_vbus_sample_tick) < SLV_VBUS_SAMPLE_TICKS) {
        return;
    }
    slv_vbus_sample_tick = now;

    const bool raw = board_per_usb_slv_vbus_raw();
    if (raw == slv_vbus_present) {
        slv_vbus_sample_count = 0;
        return;
    }

    ++slv_vbus_sample_count;
    if (slv_vbus_sample_count < SLV_VBUS_DEBOUNCE_COUNT) {
        return;
    }

    slv_vbus_present = raw;
    slv_vbus_sample_count = 0;
    reply_pending = true;

    if (!slv_vbus_present) {
        const bool on_slave_steady =
            (phase == USB_SWITCH_PHASE_IDLE || phase == USB_SWITCH_PHASE_COOLDOWN_T4) &&
            current_mode == USB_SWITCH_CONTROLLED;
        const bool switching_to_slave =
            (phase == USB_SWITCH_PHASE_POWER_OFF_T2 || phase == USB_SWITCH_PHASE_POWER_ON_T3) &&
            target_mode == USB_SWITCH_CONTROLLED;
        if (on_slave_steady || switching_to_slave) {
            abort_slave_power_loss(now);
        }
    }
}

static void handle_request(uint32_t now, uint8_t mode)
{
    if (mode > USB_SWITCH_CONTROLLED) {
        last_error = USB_SWITCH_ERR_INVALID_ARG;
        bump_event_seq();
        reply_pending = true;
        return;
    }

    if (phase != USB_SWITCH_PHASE_IDLE) {
        last_error = USB_SWITCH_ERR_BUSY;
        bump_event_seq();
        led_fx_on_usb_switch_error();
        reply_pending = true;
        printf("USB SWITCH: busy/cooldown reject (%u)\r\n", (unsigned)mode);
        return;
    }

    /* Invariant 5: idempotent request for current steady-state mode. */
    if (mode == current_mode) {
        target_mode = current_mode;
        last_error = USB_SWITCH_ERR_OK;
        reply_pending = true;
        return;
    }

    /* Invariant 3: never switch to Slave unless PB4 is present (debounced & live). */
    if (mode == USB_SWITCH_CONTROLLED && (!slv_vbus_present || !board_per_usb_slv_vbus_raw())) {
        last_error = USB_SWITCH_ERR_NO_SLAVE_VBUS;
        bump_event_seq();
        led_fx_on_usb_switch_error();
        reply_pending = true;
        printf("USB SWITCH: no SLV_VBUS reject\r\n");
        return;
    }

    target_mode = mode;
    last_error = USB_SWITCH_ERR_OK;
    printf("USB SWITCH: start -> %u\r\n", (unsigned)mode);

    if (current_mode == USB_SWITCH_DISCONNECTED) {
        /* From Disconnected -> Master/Slave: honor remaining T2 discharge window if needed. */
        hw_set_data_oe(false);
        hw_set_data_sel(mode == USB_SWITCH_CONTROLLED);
        if (power_off_recorded) {
            const uint32_t elapsed = (uint32_t)(now - last_power_off_tick);
            if (elapsed < T2_POWER_OFF_TICKS) {
                phase = USB_SWITCH_PHASE_POWER_OFF_T2;
                phase_start_tick = now;
                phase_duration_ticks = T2_POWER_OFF_TICKS - elapsed;
                reply_pending = true;
                return;
            }
            power_off_recorded = false;
        }
        hw_set_power(mode == USB_SWITCH_CONTROLLER, mode == USB_SWITCH_CONTROLLED);
        phase = USB_SWITCH_PHASE_POWER_ON_T3;
        phase_start_tick = now;
        phase_duration_ticks = T3_POWER_ON_TICKS;
        reply_pending = true;
        return;
    }

    /* Break-Before-Make: first disconnect data (PA15=1) for T1. */
    hw_set_data_oe(false);
    phase = USB_SWITCH_PHASE_DATA_OFF_T1;
    phase_start_tick = now;
    phase_duration_ticks = T1_DATA_OFF_TICKS;
    reply_pending = true;
}

static void advance_fsm(uint32_t now)
{
    if (phase == USB_SWITCH_PHASE_IDLE) {
        return;
    }
    if ((uint32_t)(now - phase_start_tick) < phase_duration_ticks) {
        return;
    }

    switch (phase) {
    case USB_SWITCH_PHASE_BOOT_WAIT:
        hw_set_data_oe(false);
        hw_set_data_sel(false);
        hw_set_power(true, false);
        phase = USB_SWITCH_PHASE_POWER_ON_T3;
        phase_start_tick = now;
        phase_duration_ticks = T3_POWER_ON_TICKS;
        break;

    case USB_SWITCH_PHASE_DATA_OFF_T1:
        hw_set_power(false, false);
        last_power_off_tick = now;
        power_off_recorded = true;
        current_mode = USB_SWITCH_DISCONNECTED;
        if (target_mode == USB_SWITCH_DISCONNECTED) {
            hw_set_data_sel(false);
            phase = USB_SWITCH_PHASE_IDLE;
            last_error = USB_SWITCH_ERR_OK;
            bump_event_seq();
            led_fx_on_usb_switch(USB_SWITCH_DISCONNECTED);
            reply_pending = true;
        } else {
            hw_set_data_sel(target_mode == USB_SWITCH_CONTROLLED);
            phase = USB_SWITCH_PHASE_POWER_OFF_T2;
            phase_start_tick = now;
            phase_duration_ticks = T2_POWER_OFF_TICKS;
        }
        break;

    case USB_SWITCH_PHASE_POWER_OFF_T2:
        if (target_mode == USB_SWITCH_CONTROLLED &&
            (!slv_vbus_present || !board_per_usb_slv_vbus_raw())) {
            abort_slave_power_loss(now);
            break;
        }
        hw_set_data_sel(target_mode == USB_SWITCH_CONTROLLED);
        hw_set_power(target_mode == USB_SWITCH_CONTROLLER,
                     target_mode == USB_SWITCH_CONTROLLED);
        power_off_recorded = false;
        phase = USB_SWITCH_PHASE_POWER_ON_T3;
        phase_start_tick = now;
        phase_duration_ticks = T3_POWER_ON_TICKS;
        break;

    case USB_SWITCH_PHASE_POWER_ON_T3:
        if (target_mode == USB_SWITCH_CONTROLLED &&
            (!slv_vbus_present || !board_per_usb_slv_vbus_raw())) {
            abort_slave_power_loss(now);
            break;
        }
        hw_set_data_oe(true);
        current_mode = target_mode;
        phase = USB_SWITCH_PHASE_COOLDOWN_T4;
        phase_start_tick = now;
        phase_duration_ticks = T4_COOLDOWN_TICKS;
        last_error = USB_SWITCH_ERR_OK;
        bump_event_seq();
        if (boot_completed) {
            led_fx_on_usb_switch(current_mode);
        } else {
            boot_completed = true;
        }
        reply_pending = true;
        break;

    case USB_SWITCH_PHASE_COOLDOWN_T4:
        phase = USB_SWITCH_PHASE_IDLE;
        reply_pending = true;
        break;

    default:
        phase = USB_SWITCH_PHASE_IDLE;
        break;
    }
}

void usb_switch_init(void)
{
    const uint32_t now = board_ticks();
    pending_req_valid = false;
    pending_req_mode = 0;
    reply_pending = false;

    hw_mst_pwr = false;
    hw_slv_pwr = false;
    hw_data_sel = false;
    hw_data_oe = false;
    hw_safe_disconnect();

    slv_vbus_present = board_per_usb_slv_vbus_raw();
    slv_vbus_sample_count = 0;
    slv_vbus_sample_tick = now;

    current_mode = USB_SWITCH_DISCONNECTED;
    target_mode = USB_SWITCH_CONTROLLER;
    boot_completed = false;
    last_power_off_tick = now;
    power_off_recorded = false;

    phase = USB_SWITCH_PHASE_BOOT_WAIT;
    phase_start_tick = now;
    phase_duration_ticks = BOOT_STABILIZE_TICKS;

    last_error = USB_SWITCH_ERR_OK;
    event_seq = 0;
}

void usb_switch_request(uint8_t mode)
{
    pending_req_mode = mode;
    pending_req_valid = true;
}

void usb_switch_request_query(void)
{
    reply_pending = true;
}

void usb_switch_poll(void)
{
    const uint32_t now = board_ticks();

    /* Expire the discharge timestamp once T2 has elapsed to prevent 32-bit wrap aliasing. */
    if (power_off_recorded && (uint32_t)(now - last_power_off_tick) >= T2_POWER_OFF_TICKS) {
        power_off_recorded = false;
    }

    poll_slv_vbus(now);

    uint32_t irq_state;
    SYS_DisableAllIrq(&irq_state);
    const bool has_req = pending_req_valid;
    const uint8_t req_mode = pending_req_mode;
    pending_req_valid = false;
    SYS_RecoverIrq(irq_state);

    if (has_req) {
        handle_request(now, req_mode);
    }

    advance_fsm(now);
}

bool usb_switch_take_reply(uint8_t out_report[KVM_COMMAND_REPORT_SIZE])
{
    uint32_t irq_state;
    SYS_DisableAllIrq(&irq_state);
    const bool pending = reply_pending;
    reply_pending = false;
    SYS_RecoverIrq(irq_state);

    if (!pending) {
        return false;
    }

    memset(out_report, 0, KVM_COMMAND_REPORT_SIZE);
    out_report[0] = CMD_USB_SWITCH_CODE;
    out_report[1] = 0;
    out_report[2] = USB_SWITCH_QUERY;
    out_report[3] = (hw_mst_pwr || hw_slv_pwr) ? 1U : 0U;
    out_report[4] = hw_data_sel ? 1U : 0U;
    out_report[5] = hw_data_oe ? 0U : 1U;
    out_report[6] = 2U; /* hw_rev = 2 (Board2) */

    const bool is_busy =
        phase != USB_SWITCH_PHASE_IDLE && phase != USB_SWITCH_PHASE_COOLDOWN_T4;
    const bool is_cooldown = phase == USB_SWITCH_PHASE_COOLDOWN_T4;

    uint8_t flags = 0;
    if (hw_mst_pwr) {
        flags |= USB_SWITCH_FLAG_MST_PWR;
    }
    if (hw_slv_pwr) {
        flags |= USB_SWITCH_FLAG_SLV_PWR;
    }
    if (slv_vbus_present) {
        flags |= USB_SWITCH_FLAG_SLV_VBUS;
    }
    if (is_busy) {
        flags |= USB_SWITCH_FLAG_BUSY;
    }
    if (is_cooldown) {
        flags |= USB_SWITCH_FLAG_COOLDOWN;
    }
    out_report[7] = flags;

    out_report[8] = (uint8_t)((target_mode & 0x03U) |
                              (((uint8_t)phase & 0x07U) << 2) |
                              (T2_PRESET_200MS << 5));
    out_report[9] = (uint8_t)(((uint8_t)last_error & 0x0FU) |
                              ((event_seq & 0x0FU) << 4));
    return true;
}

#else /* KVM_BOARD_REV == 1 */

void usb_switch_init(void)
{
    pending_req_valid = false;
    pending_req_mode = 0;
    reply_pending = false;
}

void usb_switch_request(uint8_t mode)
{
    pending_req_mode = mode;
    pending_req_valid = true;
}

void usb_switch_request_query(void)
{
    reply_pending = true;
}

void usb_switch_poll(void)
{
    uint32_t irq_state;
    SYS_DisableAllIrq(&irq_state);
    const bool has_req = pending_req_valid;
    const uint8_t req_mode = pending_req_mode;
    pending_req_valid = false;
    SYS_RecoverIrq(irq_state);

    if (has_req && req_mode <= USB_SWITCH_CONTROLLED) {
        board_set_usb_switch(req_mode);
        led_fx_on_usb_switch(req_mode);
        printf("USB SWITCH: %u\r\n", (unsigned)req_mode);
    }
}

bool usb_switch_take_reply(uint8_t out_report[KVM_COMMAND_REPORT_SIZE])
{
    uint32_t irq_state;
    SYS_DisableAllIrq(&irq_state);
    const bool pending = reply_pending;
    reply_pending = false;
    SYS_RecoverIrq(irq_state);

    if (!pending) {
        return false;
    }

    memset(out_report, 0, KVM_COMMAND_REPORT_SIZE);
    out_report[0] = CMD_USB_SWITCH_CODE;
    out_report[1] = 0;
    out_report[2] = USB_SWITCH_QUERY;
    board_read_usb_switch(&out_report[3]);
    return true;
}

#endif
