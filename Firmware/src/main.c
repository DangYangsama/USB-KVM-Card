#include "CH58x_common.h"
#include "board.h"
#include "kvm.h"
#include "usb_device.h"

int main(void)
{
    SetSysClock(CLK_SOURCE_PLL_60MHz);
    board_init();
    mDelaymS(100);

    kvm_usb_init();
    for (;;) {
        kvm_poll();
        mDelayuS(1000);
    }
}
