#include <assert.h>
#include <stdio.h>
#include <string.h>

#include "board.h"
#include "led_fx.h"
#include "usb_device.h"

static uint32_t ticks;
static KvmUsbState usb_state;
static bool reenumerating;
static bool ready;
static uint8_t shown[3];
static unsigned attempts;
static unsigned irq_depth;

uint32_t board_ticks(void)
{
    return ticks;
}

bool board_try_set_pixel(const uint8_t grb[3])
{
    assert(irq_depth == 0);
    ++attempts;
    if (!ready) {
        return false;
    }
    memcpy(shown, grb, sizeof(shown));
    return true;
}

KvmUsbState kvm_usb_state(void)
{
    return usb_state;
}

bool kvm_usb_reenumerating(void)
{
    return reenumerating;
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

static void advance(unsigned ms)
{
    ticks += ms * BOARD_TICKS_PER_MS;
    led_fx_poll();
}

static void reset_at(KvmUsbState state, uint32_t start)
{
    ticks = start;
    usb_state = state;
    reenumerating = false;
    ready = true;
    attempts = irq_depth = 0;
    memset(shown, 0, sizeof(shown));
    led_fx_init();
    advance(512);
}

static unsigned peak(void)
{
    unsigned value = shown[0] > shown[1] ? shown[0] : shown[1];
    return value > shown[2] ? value : shown[2];
}

static void assert_background_after(unsigned elapsed_ms, const uint8_t expected[3])
{
    reset_at(KVM_USB_BOOT, 0);
    for (unsigned ms = 0; ms < elapsed_ms; ms += 16) {
        advance(16);
    }
    assert(memcmp(shown, expected, sizeof(shown)) == 0);
}

static void test_mode_d_and_input_edges(void)
{
    reset_at(KVM_USB_BOOT, 0);
    uint8_t report[8] = {0, 0, 4};
    const unsigned before = attempts;
    led_fx_on_keyboard(report);
    assert(attempts == before);
    advance(16);
    assert(peak() == 33);
    uint8_t first[3];
    memcpy(first, shown, sizeof(first));
    advance(64);
    assert(memcmp(first, shown, sizeof(first)) != 0);
    for (unsigned i = 0; i < 121; ++i) {
        led_fx_on_keyboard(report);
        advance(16);
    }
    uint8_t idle[3];
    memcpy(idle, shown, sizeof(idle));
    assert_background_after(2016, idle);

    reset_at(KVM_USB_BOOT, 0);
    const uint8_t relative[4] = {0, 1, 0, 0};
    led_fx_on_mouse_rel(relative);
    advance(16);
    for (unsigned i = 0; i < 93; ++i) {
        advance(16);
        assert(peak() == 33);
    }
    advance(160);
    assert(peak() > 0 && peak() < 33);
    advance(160);
    memcpy(idle, shown, sizeof(idle));
    assert_background_after(1824, idle);

    reset_at(KVM_USB_BOOT, 0);
    const uint8_t absolute[6] = {0, 20, 1, 30, 2, 0};
    for (unsigned i = 0; i < 126; ++i) {
        led_fx_on_mouse_abs(absolute);
        advance(16);
    }
    memcpy(idle, shown, sizeof(idle));
    assert_background_after(2016, idle);

    reset_at(KVM_USB_BOOT, 0);
    const uint8_t wheel[4] = {0, 0, 0, 255};
    const uint8_t click[4] = {1, 0, 0, 0};
    led_fx_on_mouse_rel(wheel);
    advance(16);
    assert(peak() == 33 && shown[1] > shown[2]);
    advance(2000);
    led_fx_on_mouse_rel(click);
    advance(16);
    assert(peak() == 33 && shown[1] > shown[2]);

    reset_at(KVM_USB_BOOT, 0);
    uint8_t motion[4] = {0, 1, 0, 0};
    led_fx_on_mouse_rel(motion);
    advance(16);
    memcpy(first, shown, sizeof(first));
    for (unsigned i = 0; i < 128; ++i) {
        motion[1] = i % 2 == 0 ? 120 : 255;
        led_fx_on_mouse_rel(motion);
        advance(16);
        assert(peak() == 33);
        if (i == 31) {
            const uint8_t quarter[3] = {33, 6, 0};
            assert(memcmp(shown, quarter, sizeof(shown)) == 0);
        }
    }
    assert(memcmp(shown, first, sizeof(first)) == 0);
}

static void test_lock_and_switch_alerts(void)
{
    reset_at(KVM_USB_BOOT, 0);
    led_fx_on_kbd_leds(1);
    advance(16);
    assert(peak() == 33 && shown[0] > 0 && shown[1] > shown[2] && shown[2] > 0);
    uint8_t gold[3];
    memcpy(gold, shown, sizeof(gold));
    advance(80);
    assert(peak() == 0);
    advance(64);
    assert(memcmp(shown, gold, sizeof(gold)) == 0);
    advance(80);
    assert(shown[1] == 0 && shown[2] > 0);
    led_fx_on_kbd_leds(1);
    advance(16);
    assert(shown[1] == 0);
    led_fx_on_kbd_leds(0);
    advance(16);
    assert(shown[1] <= 2 && shown[2] == 33 && shown[0] > shown[1]);
    advance(112);
    assert(shown[1] == 0);
    led_fx_on_kbd_leds(1);
    advance(16);
    assert(memcmp(shown, gold, sizeof(gold)) == 0);

    led_fx_on_usb_switch(USB_SWITCH_CONTROLLER);
    advance(16);
    assert(shown[0] > 0 && shown[1] == 0 && shown[2] > 0 && peak() == 33);
    advance(80);
    assert(peak() == 0);
    advance(64);
    assert(peak() == 33);
    led_fx_on_usb_switch(USB_SWITCH_CONTROLLED);
    advance(16);
    assert(shown[0] == 33 && shown[1] == 0 && shown[2] < shown[0]);
    led_fx_on_usb_switch(USB_SWITCH_DISCONNECTED);
    advance(16);
    assert(shown[1] == 33 && shown[0] == 0 && shown[2] == 0);
    advance(96);
    assert(shown[1] > 0 && shown[1] < 33);
    advance(112);
    assert(shown[1] == 0 && shown[2] > 0);

    led_fx_on_usb_switch_error();
    advance(16);
    unsigned error_pulses = 0;
    bool error_was_lit = false;
    for (unsigned age = 0; age < 300; age += 16) {
        const bool lit = age % 120 < 60;
        if (lit) {
            assert(shown[1] == 33 && shown[0] == 0 && shown[2] == 0);
            if (!error_was_lit) {
                ++error_pulses;
            }
        } else {
            assert(peak() == 0);
        }
        error_was_lit = lit;
        advance(16);
    }
    assert(error_pulses == 3);
    assert(shown[1] == 0 && shown[2] > 0);
}

static void test_caps_lock_flash_counts(void)
{
    for (unsigned enabled = 0; enabled < 2; ++enabled) {
        reset_at(KVM_USB_BOOT, 0);
        if (!enabled) {
            led_fx_on_kbd_leds(2);
            advance(16);
        }
        const uint8_t key[8] = {0, 0, 4};
        led_fx_on_keyboard(key);
        const uint8_t leds = enabled ? 2 : 0;
        led_fx_on_kbd_leds(leds);
        advance(16);
        if (enabled) {
            assert(shown[0] == 33 && shown[2] > shown[1] && shown[1] > 0 && shown[2] < shown[0]);
        } else {
            assert(shown[1] == 33 && shown[0] > shown[2] && shown[2] > 0 && shown[0] < shown[1]);
        }
        uint8_t flash_color[3];
        memcpy(flash_color, shown, sizeof(flash_color));
        const unsigned flashes = 4;
        const unsigned duration = flashes * 240 - 112;
        unsigned pulses = 0;
        bool was_lit = false;
        for (unsigned age = 0; age < duration; age += 16) {
            const bool lit = age % 240 < 128;
            if (lit) {
                assert(memcmp(shown, flash_color, sizeof(flash_color)) == 0);
                if (!was_lit) {
                    ++pulses;
                }
            } else {
                assert(peak() == 0);
            }
            was_lit = lit;
            led_fx_on_kbd_leds(leds);
            advance(16);
        }
        assert(pulses == flashes);
        assert(memcmp(shown, flash_color, sizeof(flash_color)) != 0);
    }
}

static void test_secure_attention_and_reenumeration(void)
{
    reset_at(KVM_USB_REPORT, 0);
    const uint8_t chord[8] = {0x50, 0, 0x4C};
    led_fx_on_keyboard(chord);
    advance(16);
    assert(shown[1] == 33 && shown[0] == 0 && shown[2] == 0);
    advance(64);
    assert(shown[2] == 33 && shown[1] == 0);
    for (unsigned i = 0; i < 16; ++i) {
        led_fx_on_keyboard(chord);
        advance(16);
    }
    assert(peak() == 33 && shown[0] > 0);

    usb_state = KVM_USB_UNCONFIGURED;
    reenumerating = true;
    advance(16);
    assert(shown[0] == 0 && shown[1] > 0 && shown[2] == 33);
    advance(80);
    assert(peak() == 0);
    advance(80);
    assert(shown[0] == 0 && shown[1] > 0 && shown[2] == 33);
    usb_state = KVM_USB_REPORT;
    reenumerating = false;
    advance(16);
    assert(shown[0] == 33 && shown[1] == 0 && shown[2] < shown[0]);
    uint8_t connected[3];
    memcpy(connected, shown, sizeof(connected));
    advance(128);
    assert(memcmp(connected, shown, sizeof(connected)) != 0);
}

static void test_ambient_brightness_and_periods(void)
{
    const KvmUsbState states[] = {
        KVM_USB_UNCONFIGURED, KVM_USB_SUSPENDED, KVM_USB_BOOT, KVM_USB_REPORT,
    };
    const unsigned periods[] = {2800, 4000, 2200, 2800};
    for (unsigned state = 0; state < 4; ++state) {
        reset_at(states[state], 0);
        unsigned maximum = 0;
        unsigned minimum = 255;
        uint8_t initial[3];
        memcpy(initial, shown, sizeof(initial));
        for (unsigned ms = 0; ms < 2 * periods[state]; ms += 16) {
            advance(16);
            assert(peak() <= 33);
            if (peak() > maximum) {
                maximum = peak();
            }
            if (peak() < minimum) {
                minimum = peak();
            }
            if (peak() != 0) {
                if (state == 0) {
                    assert(shown[1] >= shown[0] && shown[2] == 0);
                } else if (state == 1) {
                    assert(shown[0] == 0 && shown[2] >= shown[1]);
                } else {
                    assert(shown[1] <= shown[0] && shown[0] <= shown[2]);
                }
            }
        }
        assert(maximum == 33);
        assert(minimum == 0);
        if (periods[state] % 16 == 0) {
            assert(memcmp(initial, shown, sizeof(initial)) == 0);
        }
    }
}

static void test_manual_retry_and_clock_wrap(void)
{
    reset_at(KVM_USB_BOOT, 0);
    const uint8_t manual[3] = {255, 17, 81};
    const unsigned before = attempts;
    led_fx_on_pixel_cmd(manual);
    assert(attempts == before);
    ready = false;
    advance(16);
    assert(memcmp(shown, manual, sizeof(shown)) != 0);
    ready = true;
    led_fx_poll();
    assert(memcmp(shown, manual, sizeof(shown)) == 0);
    const unsigned flushed = attempts;
    led_fx_poll();
    assert(attempts == flushed);
    led_fx_on_kbd_leds(2);
    reenumerating = true;
    advance(1000);
    assert(memcmp(shown, manual, sizeof(shown)) == 0);

    reset_at(KVM_USB_BOOT, UINT32_MAX - 520U * BOARD_TICKS_PER_MS);
    const uint8_t motion[4] = {0, 1, 0, 0};
    led_fx_on_mouse_rel(motion);
    advance(16);
    assert(peak() == 33);
    for (unsigned i = 0; i < 5000; ++i) {
        advance(16);
    }
    uint8_t idle[3];
    memcpy(idle, shown, sizeof(idle));
    assert_background_after(80016, idle);
}

int main(void)
{
    test_mode_d_and_input_edges();
    test_lock_and_switch_alerts();
    test_caps_lock_flash_counts();
    test_secure_attention_and_reenumeration();
    test_ambient_brightness_and_periods();
    test_manual_retry_and_clock_wrap();
    puts("LED effects: all tests passed");
    return 0;
}
