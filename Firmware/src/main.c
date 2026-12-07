#include "CH58x_common.h"
#include "board.h"
#include "kvm.h"
#include "led_fx.h"
#include "usb_device.h"

int main(void)
{
    SetSysClock(CLK_SOURCE_PLL_60MHz);
    board_init();
    mDelaymS(100);

    led_fx_init();
    kvm_usb_init();
    for (;;) {
        kvm_poll();
        led_fx_poll();
    }
}
