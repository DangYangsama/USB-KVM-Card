#ifndef KVM_LED_FX_H
#define KVM_LED_FX_H

#include <stdint.h>

void led_fx_init(void);
void led_fx_poll(void);
void led_fx_on_keyboard(const uint8_t report[8]);
void led_fx_on_mouse_abs(const uint8_t report[6]);
void led_fx_on_mouse_rel(const uint8_t report[4]);
void led_fx_on_kbd_leds(uint8_t leds);
void led_fx_on_usb_switch(uint8_t mode);
void led_fx_on_usb_switch_error(void);
void led_fx_on_pixel_cmd(const uint8_t grb[3]);

#endif
