#include "CH58x_common.h"
#include "board.h"

#define USB_SWITCH_POWER_PIN GPIO_Pin_4
#define USB_SWITCH_SELECT_PIN GPIO_Pin_7
#define USB_SWITCH_ENABLE_PIN GPIO_Pin_12
#define WS2812_PIN GPIO_Pin_13

static uint8_t usb_switch_supported;

void board_init(void)
{
    static const uint8_t startup_grb[3] = {0, 5, 0};

    GPIOA_SetBits(GPIO_Pin_9);
    GPIOA_ModeCfg(GPIO_Pin_8, GPIO_ModeIN_PU);
    GPIOA_ModeCfg(GPIO_Pin_9, GPIO_ModeOut_PP_5mA);
    UART1_DefInit();
    printf("start\n");

    /* Sample the hardware strap before turning PB4 into an output. */
    usb_switch_supported = GPIOB_ReadPortPin(USB_SWITCH_POWER_PIN) != 0;
    GPIOB_ModeCfg(USB_SWITCH_POWER_PIN, GPIO_ModeOut_PP_20mA);
    GPIOB_ModeCfg(USB_SWITCH_SELECT_PIN, GPIO_ModeOut_PP_5mA);
    GPIOA_ModeCfg(USB_SWITCH_ENABLE_PIN, GPIO_ModeOut_PP_5mA);
    board_set_usb_switch(USB_SWITCH_CONTROLLER);

    GPIOA_ModeCfg(WS2812_PIN, GPIO_ModeOut_PP_5mA);
    printf("RGB ON\n");
    board_set_pixel(startup_grb);
}

void board_set_usb_switch(uint8_t mode)
{
    switch (mode) {
    case USB_SWITCH_DISCONNECTED:
        GPIOB_ResetBits(USB_SWITCH_POWER_PIN);
        GPIOB_SetBits(USB_SWITCH_SELECT_PIN);
        GPIOA_SetBits(USB_SWITCH_ENABLE_PIN);
        break;
    case USB_SWITCH_CONTROLLER:
        GPIOB_SetBits(USB_SWITCH_POWER_PIN);
        GPIOB_ResetBits(USB_SWITCH_SELECT_PIN);
        GPIOA_ResetBits(USB_SWITCH_ENABLE_PIN);
        break;
    case USB_SWITCH_CONTROLLED:
        GPIOB_SetBits(USB_SWITCH_POWER_PIN);
        GPIOB_SetBits(USB_SWITCH_SELECT_PIN);
        GPIOA_ResetBits(USB_SWITCH_ENABLE_PIN);
        break;
    }
}

void board_read_usb_switch(uint8_t status[USB_SWITCH_STATUS_SIZE])
{
    status[0] = GPIOB_ReadPortPin(USB_SWITCH_POWER_PIN) != 0;
    status[1] = GPIOB_ReadPortPin(USB_SWITCH_SELECT_PIN) != 0;
    status[2] = GPIOA_ReadPortPin(USB_SWITCH_ENABLE_PIN) != 0;
    status[3] = usb_switch_supported;
}

/* Preserve the original separate bit routines and their GPIO/NOP timing. */
static __attribute__((noipa)) void ws2812_bit_zero(void)
{
    GPIOA_SetBits(WS2812_PIN);
    __nop();
    __nop();
    GPIOA_ResetBits(WS2812_PIN);
}

static __attribute__((noipa)) void ws2812_bit_one(void)
{
    GPIOA_SetBits(WS2812_PIN);
    __nop();
    __nop();
    __nop();
    __nop();
    __nop();
    __nop();
    __nop();
    __nop();
    GPIOA_ResetBits(WS2812_PIN);
}

__attribute__((noipa)) void board_set_pixel(const uint8_t grb[3])
{
    for (uint8_t channel = 0; channel < 3; ++channel) {
        uint8_t byte = grb[channel];
        for (uint8_t bit = 0; bit < 8; ++bit) {
            if (byte & 0x80) {
                ws2812_bit_one();
            } else {
                ws2812_bit_zero();
            }
            byte <<= 1;
        }
    }
}