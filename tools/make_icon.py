"""Draws the app icon. Run once: python3 tools/make_icon.py"""
from PIL import Image, ImageDraw

S = 1024  # draw large, downsample for clean edges


def icon() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    # Blue vertical gradient clipped to a rounded square.
    grad = Image.new("RGBA", (S, S))
    top, bottom = (64, 156, 255), (0, 96, 223)
    px = grad.load()
    for y in range(S):
        t = y / (S - 1)
        c = tuple(round(top[i] + (bottom[i] - top[i]) * t) for i in range(3)) + (255,)
        for x in range(S):
            px[x, y] = c
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle((40, 40, S - 40, S - 40), radius=220, fill=255)
    img.paste(grad, (0, 0), mask)

    white = (255, 255, 255, 255)
    w = 56
    # Large faint frame: the original photo. Composited so it stays opaque.
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(layer).rounded_rectangle((232, 232, 792, 792), radius=64, outline=(255, 255, 255, 115), width=w)
    img = Image.alpha_composite(img, layer)
    d = ImageDraw.Draw(img)
    # Small solid frame: the resized photo, anchored bottom-left.
    d.rounded_rectangle((232, 492, 532, 792), radius=56, fill=white)
    # Arrow pointing from the top-right corner towards the small frame.
    d.line((740, 284, 590, 434), fill=white, width=w)
    d.polygon([(560, 464), (560, 330), (694, 464)], fill=white)
    return img


def main() -> None:
    big = icon()
    big.resize((256, 256), Image.LANCZOS).save("assets/icon.png")
    big.resize((256, 256), Image.LANCZOS).save(
        "assets/icon.ico", sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)]
    )
    # Logos for the optional Windows 11 package.
    for name, size in [("StoreLogo.png", 50), ("Square44x44Logo.png", 44), ("Square150x150Logo.png", 150)]:
        big.resize((size, size), Image.LANCZOS).save(f"packaging/win11/Assets/{name}")


if __name__ == "__main__":
    main()
