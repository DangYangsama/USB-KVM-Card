#include "CH58x_common.h"
#include "board.h"

#define PER_PWR_MST_PIN GPIO_Pin_4   /* PA4 -> U6 EN/UVLO (MST_VBUS, active high) */
#define PER_PWR_SLV_PIN GPIO_Pin_5   /* PA5 -> U8 EN/UVLO (SLV_VBUS, active high) */
#define PER_DATA_SEL_PIN GPIO_Pin_14 /* PA14 -> U4 S (0=Master 1D, 1=Slave 2D) */
#define PER_DATA_OEN_PIN GPIO_Pin_15 /* PA15 -> U4 OE# (0=enabled, 1=Hi-Z) */
#define SLV_VBUS_DET_PIN GPIO_Pin_4  /* PB4 -> SLV_VBUS 1:1 divider (floating input) */

#define WS2812_PIN GPIO_Pin_13
#define WS2812_RESET_TICKS (300U * (BOARD_TICKS_PER_MS / 1000U))

_Static_assert(FREQ_SYS == 60000000, "WS2812 timing requires 60 MHz");

static uint32_t last_pixel_tick;
static uint8_t last_pixel[3];
static bool pixel_sent;

void board_init(void)
{
    GPIOA_SetBits(GPIO_Pin_9);
    GPIOA_ModeCfg(GPIO_Pin_8, GPIO_ModeIN_PU);
    GPIOA_ModeCfg(GPIO_Pin_9, GPIO_ModeOut_PP_5mA);
    UART1_DefInit();
    printf("start\n");

    /* Pre-latch safe isolated state before configuring output directions (glitch-free). */
    GPIOA_SetBits(PER_DATA_OEN_PIN);
    GPIOA_ResetBits(PER_DATA_SEL_PIN | PER_PWR_MST_PIN | PER_PWR_SLV_PIN);
    GPIOA_ModeCfg(PER_PWR_MST_PIN | PER_PWR_SLV_PIN | PER_DATA_SEL_PIN | PER_DATA_OEN_PIN,
                  GPIO_ModeOut_PP_5mA);
    /* PB4 senses SLV_VBUS via 47k/47k divider (~2.5V); MUST remain floating input. */
    GPIOB_ModeCfg(SLV_VBUS_DET_PIN, GPIO_ModeIN_Floating);

    R32_PA_CLR = WS2812_PIN;
    GPIOA_ModeCfg(WS2812_PIN, GPIO_ModeOut_PP_20mA);
    SysTick->CTLR = 0;
    SysTick->CMP = UINT64_MAX;
    SysTick->CTLR = SysTick_CTLR_INIT | SysTick_CTLR_STCLK | SysTick_CTLR_STE;
    last_pixel_tick = board_ticks();
}

void board_per_usb_set_mst_pwr(bool on)
{
    if (on) {
        GPIOA_SetBits(PER_PWR_MST_PIN);
    } else {
        GPIOA_ResetBits(PER_PWR_MST_PIN);
    }
}

void board_per_usb_set_slv_pwr(bool on)
{
    if (on) {
        GPIOA_SetBits(PER_PWR_SLV_PIN);
    } else {
        GPIOA_ResetBits(PER_PWR_SLV_PIN);
    }
}

void board_per_usb_set_data_sel(bool slave)
{
    if (slave) {
        GPIOA_SetBits(PER_DATA_SEL_PIN);
    } else {
        GPIOA_ResetBits(PER_DATA_SEL_PIN);
    }
}

void board_per_usb_set_data_oe(bool enable)
{
    if (enable) {
        GPIOA_ResetBits(PER_DATA_OEN_PIN);
    } else {
        GPIOA_SetBits(PER_DATA_OEN_PIN);
    }
}

bool board_per_usb_slv_vbus_raw(void)
{
    return GPIOB_ReadPortPin(SLV_VBUS_DET_PIN) != 0;
}

uint32_t board_ticks(void)
{
    return (uint32_t)SysTick->CNT;
}

__HIGH_CODE
static void ws2812_write_grb24_ram(uint32_t grb24)
{
    uint32_t irq_state;
    SYS_DisableAllIrq(&irq_state);
    uint32_t bits = 24;
    uint32_t tmp;
    uint32_t count;

    /* Fixed-width SRAM instructions; delay loops take 3*N-1 core cycles. */
    __asm__ volatile(
        ".option push\n\t"
        ".option norvc\n\t"
        ".option norelax\n\t"
        ".balign 4\n\t"
        "1:\n\t"
        "lw    %[tmp], 0(%[pa])\n\t"
        "or    %[tmp], %[tmp], %[pin]\n\t"
        "sw    %[tmp], 0(%[pa])\n\t"
        "slli  %[tmp], %[data], 8\n\t"
        "bltz  %[tmp], 3f\n\t"
        "li    %[count], 5\n\t"
        "2:\n\t"
        "addi  %[count], %[count], -1\n\t"
        "bnez  %[count], 2b\n\t"
        "sw    %[pin], 4(%[pa])\n\t"
        "li    %[count], 14\n\t"
        "4:\n\t"
        "addi  %[count], %[count], -1\n\t"
        "bnez  %[count], 4b\n\t"
        "j     6f\n\t"
        "3:\n\t"
        "li    %[count], 12\n\t"
        "5:\n\t"
        "addi  %[count], %[count], -1\n\t"
        "bnez  %[count], 5b\n\t"
        "nop\n\t"
        "sw    %[pin], 4(%[pa])\n\t"
        "li    %[count], 8\n\t"
        "7:\n\t"
        "addi  %[count], %[count], -1\n\t"
        "bnez  %[count], 7b\n\t"
        "6:\n\t"
        "slli  %[data], %[data], 1\n\t"
        "addi  %[bits], %[bits], -1\n\t"
        "bnez  %[bits], 1b\n\t"
        ".option pop\n\t"
        : [data] "+&r"(grb24), [bits] "+&r"(bits),
          [tmp] "=&r"(tmp), [count] "=&r"(count)
        : [pa] "r"(&R32_PA_OUT), [pin] "r"(WS2812_PIN)
        : "memory");

    SYS_RecoverIrq(irq_state);
}

bool board_try_set_pixel(const uint8_t grb[3])
{
    if (pixel_sent && memcmp(grb, last_pixel, sizeof(last_pixel)) == 0) {
        return true;
    }
    if ((uint32_t)(board_ticks() - last_pixel_tick) < WS2812_RESET_TICKS) {
        return false;
    }

    const uint32_t packed = ((uint32_t)grb[0] << 16) | ((uint32_t)grb[1] << 8) | grb[2];
    ws2812_write_grb24_ram(packed);
    last_pixel_tick = board_ticks();
    memcpy(last_pixel, grb, sizeof(last_pixel));
    pixel_sent = true;
    return true;
}