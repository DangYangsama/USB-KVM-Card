#include "CH58x_common.h"
#include "board.h"
#include "led_fx.h"
#include "usb_device.h"

#define FRAME_MS 16U
#define FRAME_TICKS (FRAME_MS * BOARD_TICKS_PER_MS)
#define MAX_BRIGHTNESS 100U
#define ACTIVE_HOLD_MS 1500U
#define ACTIVE_FADE_MS 300U
#define ACTIVE_END_MS (ACTIVE_HOLD_MS + ACTIVE_FADE_MS)
#define STARTUP_MS 512U
#define CAPS_FLASH_ON_MS 128U
#define CAPS_FLASH_OFF_MS 112U
#define CAPS_FLASH_PERIOD_MS (CAPS_FLASH_ON_MS + CAPS_FLASH_OFF_MS)
#define CAPS_FLASH_MAX_MS (4U * CAPS_FLASH_PERIOD_MS - CAPS_FLASH_OFF_MS)

typedef enum {
    ALERT_NONE,
    ALERT_NUM_ON,
    ALERT_NUM_OFF,
    ALERT_CAPS_ON,
    ALERT_CAPS_OFF,
    ALERT_SWITCH_CONTROLLER,
    ALERT_SWITCH_CONTROLLED,
    ALERT_SWITCH_OFF,
    ALERT_SWITCH_ERROR,
    ALERT_SECURE_ATTENTION,
    ALERT_CONNECTED,
} Alert;

typedef struct {
    bool activity;
    Alert alert;
    bool pixel;
    uint8_t grb[3];
} LedEvents;

static const uint8_t gamma8[256] = {
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2,
    3, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6,
    6, 7, 7, 7, 8, 8, 8, 9, 9, 9, 10, 10, 11, 11, 11, 12,
    12, 13, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18, 19, 19,
    20, 20, 21, 22, 22, 23, 23, 24, 25, 25, 26, 26, 27, 28, 28, 29,
    30, 30, 31, 32, 33, 33, 34, 35, 35, 36, 37, 38, 39, 39, 40, 41,
    42, 43, 43, 44, 45, 46, 47, 48, 49, 49, 50, 51, 52, 53, 54, 55,
    56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71,
    73, 74, 75, 76, 77, 78, 79, 81, 82, 83, 84, 85, 87, 88, 89, 90,
    91, 93, 94, 95, 97, 98, 99, 100, 102, 103, 105, 106, 107, 109, 110, 111,
    113, 114, 116, 117, 119, 120, 121, 123, 124, 126, 127, 129, 130, 132, 133, 135,
    137, 138, 140, 141, 143, 145, 146, 148, 149, 151, 153, 154, 156, 158, 159, 161,
    163, 165, 166, 168, 170, 172, 173, 175, 177, 179, 181, 182, 184, 186, 188, 190,
    192, 194, 196, 197, 199, 201, 203, 205, 207, 209, 211, 213, 215, 217, 219, 221,
    223, 225, 227, 229, 231, 234, 236, 238, 240, 242, 244, 246, 248, 251, 253, 255,
};

static volatile LedEvents events;
static uint8_t keyboard[8];
static uint8_t mouse_buttons;
static uint16_t mouse_x;
static uint16_t mouse_y;
static uint8_t keyboard_leds;
static bool secure_attention_down;
static uint32_t last_frame_tick;
static uint16_t activity_age;
static uint16_t startup_age;
static uint16_t alert_age;
static uint16_t ambient_phase;
static uint16_t topology_phase;
static uint8_t rainbow_hue;
static Alert alert;
static KvmUsbState last_usb_state;
static bool was_reenumerating;
static bool manual_pixel;
static uint8_t manual_grb[3];
static uint8_t output_grb[3];
static bool output_pending;

static uint16_t advance_age(uint16_t age, uint32_t delta, uint16_t limit)
{
    return delta >= (uint32_t)(limit - age) ? limit : age + delta;
}

static void hsv_to_grb(uint8_t hue, uint8_t saturation, uint8_t value, uint8_t grb[3])
{
    const uint16_t wheel = (uint16_t)hue * 6U;
    const uint8_t fraction = wheel & 0xFF;
    const uint8_t p = (uint16_t)value * (255U - saturation) / 255U;
    const uint8_t q = (uint16_t)value * (255U - (uint16_t)saturation * fraction / 255U) / 255U;
    const uint8_t t = (uint16_t)value * (255U - (uint16_t)saturation * (255U - fraction) / 255U) / 255U;

    switch (wheel >> 8) {
    case 0: grb[0] = t; grb[1] = value; grb[2] = p; break;
    case 1: grb[0] = value; grb[1] = q; grb[2] = p; break;
    case 2: grb[0] = value; grb[1] = p; grb[2] = t; break;
    case 3: grb[0] = q; grb[1] = p; grb[2] = value; break;
    case 4: grb[0] = p; grb[1] = t; grb[2] = value; break;
    default: grb[0] = p; grb[1] = value; grb[2] = q; break;
    }
}

static void render_ambient(KvmUsbState state, uint32_t elapsed, uint8_t grb[3])
{
    uint16_t period;
    uint8_t hue;
    uint8_t saturation = 255;
    switch (state) {
    case KVM_USB_UNCONFIGURED: period = 2800; hue = 24; break;
    case KVM_USB_SUSPENDED: period = 4000; hue = 192; break;
    case KVM_USB_BOOT: period = 2200; hue = 128; break;
    default: period = 2800; hue = 148; saturation = 200; break;
    }
    if (state != last_usb_state) {
        ambient_phase = 0;
        last_usb_state = state;
    }
    ambient_phase = (ambient_phase + elapsed) % period;
    const uint16_t half = period / 2;
    const uint32_t triangle = (uint32_t)(ambient_phase < half ? ambient_phase : period - ambient_phase) * 255U / half;
    const uint32_t smooth = (triangle * triangle * (765U - 2U * triangle) + 32512U) / 65025U;
    const uint8_t value = (MAX_BRIGHTNESS * smooth + 127U) / 255U;
    hsv_to_grb(hue, saturation, value, grb);
}

static bool render_alert(uint8_t grb[3])
{
    uint16_t duration = 220;
    uint8_t hue = 128;
    uint8_t saturation = 255;
    uint8_t value = MAX_BRIGHTNESS;
    uint16_t flash_on_ms = 80;
    uint16_t flash_period_ms = 140;
    bool flashing = true;

    switch (alert) {
    case ALERT_NUM_ON: hue = 32; saturation = 100; break;
    case ALERT_NUM_OFF: hue = 148; saturation = 200; duration = 100; flashing = false; break;
    case ALERT_CAPS_ON:
    case ALERT_CAPS_OFF:
        hue = alert == ALERT_CAPS_ON ? 100 : 4;
        saturation = 180;
        flash_on_ms = CAPS_FLASH_ON_MS;
        flash_period_ms = CAPS_FLASH_PERIOD_MS;
        duration = CAPS_FLASH_MAX_MS;
        break;
    case ALERT_SWITCH_CONTROLLER: hue = 128; break;
    case ALERT_SWITCH_CONTROLLED: hue = 96; break;
    case ALERT_SWITCH_OFF:
        hue = 0;
        duration = 200;
        flashing = false;
        value = alert_age < duration ? MAX_BRIGHTNESS * (duration - alert_age) / duration : 0;
        break;
    case ALERT_SWITCH_ERROR:
        hue = 0;
        saturation = 255;
        flash_on_ms = 60;
        flash_period_ms = 120;
        duration = 300;
        flashing = true;
        break;
    case ALERT_SECURE_ATTENTION:
        hue = (alert_age / 50) % 2 == 0 ? 0 : 170;
        duration = 300;
        flashing = false;
        break;
    case ALERT_CONNECTED: hue = 96; duration = 120; flashing = false; break;
    default: return false;
    }
    if (alert_age >= duration) {
        alert = ALERT_NONE;
        return false;
    }
    if (flashing && alert_age % flash_period_ms >= flash_on_ms) {
        value = 0;
    }
    hsv_to_grb(hue, saturation, value, grb);
    return true;
}

void led_fx_init(void)
{
    events = (LedEvents){0};
    memset(keyboard, 0, sizeof(keyboard));
    mouse_buttons = 0;
    mouse_x = mouse_y = 0;
    keyboard_leds = 0;
    secure_attention_down = false;
    last_frame_tick = board_ticks() - FRAME_TICKS;
    activity_age = ACTIVE_END_MS;
    startup_age = alert_age = ambient_phase = topology_phase = 0;
    rainbow_hue = 0;
    alert = ALERT_NONE;
    last_usb_state = KVM_USB_UNCONFIGURED;
    was_reenumerating = manual_pixel = output_pending = false;
}

void led_fx_on_keyboard(const uint8_t report[8])
{
    if (report[0] != keyboard[0] || memcmp(report + 2, keyboard + 2, 6) != 0) {
        events.activity = true;
    }
    bool delete_down = false;
    for (uint8_t i = 2; i < 8; ++i) {
        delete_down |= report[i] == 0x4C;
    }
    const bool chord = (report[0] & 0x11) != 0 && (report[0] & 0x44) != 0 && delete_down;
    if (chord && !secure_attention_down) {
        events.alert = ALERT_SECURE_ATTENTION;
    }
    secure_attention_down = chord;
    memcpy(keyboard, report, sizeof(keyboard));
}

void led_fx_on_mouse_abs(const uint8_t report[6])
{
    const uint16_t x = report[1] | ((uint16_t)report[2] << 8);
    const uint16_t y = report[3] | ((uint16_t)report[4] << 8);
    if (x != mouse_x || y != mouse_y || report[0] != mouse_buttons || report[5] != 0) {
        events.activity = true;
    }
    mouse_x = x;
    mouse_y = y;
    mouse_buttons = report[0];
}

void led_fx_on_mouse_rel(const uint8_t report[4])
{
    if (report[1] != 0 || report[2] != 0 || report[3] != 0 || report[0] != mouse_buttons) {
        events.activity = true;
    }
    mouse_buttons = report[0];
}

void led_fx_on_kbd_leds(uint8_t leds)
{
    const uint8_t changed = leds ^ keyboard_leds;
    if ((changed & 2) != 0) {
        events.alert = (leds & 2) != 0 ? ALERT_CAPS_ON : ALERT_CAPS_OFF;
    } else if ((changed & 1) != 0) {
        events.alert = (leds & 1) != 0 ? ALERT_NUM_ON : ALERT_NUM_OFF;
    }
    keyboard_leds = leds;
}

void led_fx_on_usb_switch(uint8_t mode)
{
    switch (mode) {
    case USB_SWITCH_DISCONNECTED: events.alert = ALERT_SWITCH_OFF; break;
    case USB_SWITCH_CONTROLLER: events.alert = ALERT_SWITCH_CONTROLLER; break;
    case USB_SWITCH_CONTROLLED: events.alert = ALERT_SWITCH_CONTROLLED; break;
    }
}

void led_fx_on_usb_switch_error(void)
{
    events.alert = ALERT_SWITCH_ERROR;
}

void led_fx_on_pixel_cmd(const uint8_t grb[3])
{
    for (uint8_t i = 0; i < 3; ++i) {
        events.grb[i] = grb[i];
    }
    events.pixel = true;
}

void led_fx_poll(void)
{
    const uint32_t frames = (uint32_t)(board_ticks() - last_frame_tick) / FRAME_TICKS;
    if (frames != 0) {
        last_frame_tick += frames * FRAME_TICKS;
        const uint32_t elapsed = frames * FRAME_MS;
        uint32_t irq_state;
        SYS_DisableAllIrq(&irq_state);
        const LedEvents pending = events;
        events.activity = events.pixel = false;
        events.alert = ALERT_NONE;
        const KvmUsbState usb_state = kvm_usb_state();
        const bool reenumerating = kvm_usb_reenumerating();
        SYS_RecoverIrq(irq_state);

        activity_age = pending.activity ? 0 : advance_age(activity_age, elapsed, ACTIVE_END_MS);
        startup_age = advance_age(startup_age, elapsed, STARTUP_MS);
        alert_age = advance_age(alert_age, elapsed, CAPS_FLASH_MAX_MS);
        if (pending.alert != ALERT_NONE) {
            alert = pending.alert;
            alert_age = 0;
        }
        if (was_reenumerating && !reenumerating && usb_state != KVM_USB_UNCONFIGURED) {
            alert = ALERT_CONNECTED;
            alert_age = 0;
        }
        if (reenumerating && !was_reenumerating) {
            topology_phase = 0;
        } else {
            topology_phase = (topology_phase + elapsed) % 160U;
        }
        was_reenumerating = reenumerating;
        if (pending.pixel) {
            memcpy(manual_grb, pending.grb, sizeof(manual_grb));
            manual_pixel = true;
        }

        render_ambient(usb_state, elapsed, output_grb);
        if (activity_age < ACTIVE_END_MS) {
            rainbow_hue += 2U * frames;
            uint8_t active[3];
            hsv_to_grb(rainbow_hue, 255, MAX_BRIGHTNESS, active);
            const uint16_t alpha = activity_age <= ACTIVE_HOLD_MS ? 255 :
                                  (ACTIVE_END_MS - activity_age) * 255U / ACTIVE_FADE_MS;
            for (uint8_t i = 0; i < 3; ++i) {
                output_grb[i] = ((uint16_t)active[i] * alpha +
                                (uint16_t)output_grb[i] * (255U - alpha)) / 255U;
            }
        } else if (startup_age < STARTUP_MS) {
            hsv_to_grb(startup_age / 2, 255, MAX_BRIGHTNESS, output_grb);
        }
        if (reenumerating) {
            hsv_to_grb(192, 255, topology_phase < 80 ? MAX_BRIGHTNESS : 0, output_grb);
        } else {
            render_alert(output_grb);
        }
        for (uint8_t i = 0; i < 3; ++i) {
            output_grb[i] = gamma8[output_grb[i]];
        }
        if (manual_pixel) {
            memcpy(output_grb, manual_grb, sizeof(output_grb));
        }
        output_pending = true;
    }
    if (output_pending && board_try_set_pixel(output_grb)) {
        output_pending = false;
    }
}
