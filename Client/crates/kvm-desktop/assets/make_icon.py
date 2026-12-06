"""Generate the Windows icon; same geometry as the in-app logo. Run: python make_icon.py"""

from pathlib import Path

from PIL import Image, ImageDraw

ACCENT = (0x4C, 0x8D, 0xFF, 255)
WHITE = (0xFF, 0xFF, 0xFF, 255)
SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
SUPERSAMPLE = 4


def draw(size: int) -> Image.Image:
    """Render the logo at ``size`` pixels, using 4x supersampling."""
    canvas = size * SUPERSAMPLE
    image = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
    painter = ImageDraw.Draw(image)
    unit = size / 64.0 * SUPERSAMPLE

    def box(*values: float) -> list[float]:
        return [value * unit for value in values]

    painter.rounded_rectangle(box(4, 4, 60, 60), radius=15 * unit, fill=ACCENT)
    # Monitor frame, screen, neck and stand.
    painter.rectangle(box(18, 20, 47, 43), fill=WHITE)
    painter.rectangle(box(21, 23, 44, 40), fill=ACCENT)
    painter.rectangle(box(30, 42, 35, 51), fill=WHITE)
    painter.rectangle(box(24, 50, 41, 54), fill=WHITE)

    return image.resize((size, size), Image.Resampling.LANCZOS)


def main() -> None:
    frames = {size: draw(size) for size in SIZES}
    # 256px is the runtime window icon; PNG-compressed frames keep the .ico small.
    frames[256].save(
        Path(__file__).with_name("usb-kvm-card.ico"),
        format="ICO",
        sizes=[(size, size) for size in SIZES],
        bitmap_format="png",
    )


if __name__ == "__main__":
    main()
