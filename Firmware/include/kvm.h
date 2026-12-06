#ifndef KVM_COMMAND_H
#define KVM_COMMAND_H

#include <stdint.h>

enum {
    KVM_COMMAND_REPORT_SIZE = 10,
    KVM_KEYBOARD_REPORT_SIZE = 8,
    KVM_MOUSE_REPORT_SIZE = 6,
    KVM_MOUSE_REL_REPORT_SIZE = 4,
    KVM_PAYLOAD_OFFSET = 2,
};

void kvm_handle_command(const uint8_t report[KVM_COMMAND_REPORT_SIZE]);
void kvm_set_keyboard_leds(uint8_t leds);
/* Main-loop work: staged topology switch and protocol status. */
void kvm_poll(void);

#endif
