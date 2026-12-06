#include "CH58x_common.h"
#include "board.h"
#include "usb_device.h"

int main(void)
{
    SetSysClock(CLK_SOURCE_PLL_60MHz);
    board_init();
    mDelaymS(100);

    kvm_usb_init();
    for (;;) {
        mDelayuS(1000);
    }
}