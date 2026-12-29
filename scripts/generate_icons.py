"""Generate Cirro icon asset set (web favicons, PWA, Android, Windows, macOS)."""
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent


def render_master(size: int = 1024) -> Image.Image:
    """Render the Cirro geometric layered cloud-vault mark at `size` x `size`."""
    scale = size / 64.0
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))

    # Build diagonal blue gradient background (#1D4ED8 -> #2563EB -> #3B82F6).
    grad = Image.new("RGBA", (size, size))
    px = grad.load()
    c0 = (0x1D, 0x4E, 0xD8)
    c1 = (0x25, 0x63, 0xEB)
    c2 = (0x3B, 0x82, 0xF6)
    denom = float(max(1, (size - 1) * 2))
    for y in range(size):
        for x in range(size):
            t = (x + y) / denom
            if t < 0.55:
                u = t / 0.55
                r = int(c0[0] + (c1[0] - c0[0]) * u)
                g = int(c0[1] + (c1[1] - c0[1]) * u)
                b = int(c0[2] + (c1[2] - c0[2]) * u)
            else:
                u = (t - 0.55) / 0.45
                r = int(c1[0] + (c2[0] - c1[0]) * u)
                g = int(c1[1] + (c2[1] - c1[1]) * u)
                b = int(c1[2] + (c2[2] - c1[2]) * u)
            px[x, y] = (r, g, b, 255)

    # Rounded squircle mask.
    mask = Image.new("L", (size, size), 0)
    mdraw = ImageDraw.Draw(mask)
    pad = round(2 * scale)
    radius = round(15 * scale)
    mdraw.rounded_rectangle([pad, pad, size - pad, size - pad], radius=radius, fill=255)
    img.paste(grad, (0, 0), mask)

    # Overlay layer for translucent crisp pills.
    overlay = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(overlay)

    # Top strata pill (offset left, soft ice white)
    draw.rounded_rectangle(
        [round(14 * scale), round(16 * scale), round(40 * scale), round(25 * scale)],
        radius=round(4.5 * scale),
        fill=(0xEF, 0xF6, 0xFF, 242),
    )
    # Middle strata pill (full width, pure white)
    draw.rounded_rectangle(
        [round(14 * scale), round(28.5 * scale), round(50 * scale), round(37.5 * scale)],
        radius=round(4.5 * scale),
        fill=(255, 255, 255, 255),
    )
    # Amber vault/file dot inside middle pill
    cx, cy, cr = 44 * scale, 33 * scale, 2.6 * scale
    draw.ellipse([round(cx - cr), round(cy - cr), round(cx + cr), round(cy + cr)], fill=(0xF5, 0x9E, 0x0B, 255))
    # Bottom strata pill (offset right, pale sky)
    draw.rounded_rectangle(
        [round(21 * scale), round(41 * scale), round(50 * scale), round(50 * scale)],
        radius=round(4.5 * scale),
        fill=(0xDB, 0xEA, 0xFE, 235),
    )

    return Image.alpha_composite(img, overlay)


def save_resized(master: Image.Image, path: Path, size: int) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    master.resize((size, size), Image.Resampling.LANCZOS).save(path, format="PNG", optimize=True)


def main() -> None:
    master = render_master(1024)

    # Web icons
    save_resized(master, ROOT / "src" / "app" / "apple-icon.png", 180)
    save_resized(master, ROOT / "public" / "icon-192.png", 192)
    save_resized(master, ROOT / "public" / "icon-512.png", 512)
    master.save(
        ROOT / "src" / "app" / "favicon.ico",
        format="ICO",
        sizes=[(16, 16), (32, 32), (48, 48)],
    )

    # Android mipmaps
    android_res = ROOT / "flutter_app" / "android" / "app" / "src" / "main" / "res"
    for folder, sz in [
        ("mipmap-mdpi", 48),
        ("mipmap-hdpi", 72),
        ("mipmap-xhdpi", 96),
        ("mipmap-xxhdpi", 144),
        ("mipmap-xxxhdpi", 192),
    ]:
        target = android_res / folder / "ic_launcher.png"
        if target.parent.exists():
            save_resized(master, target, sz)

    # Windows multi-resolution app icon
    win_ico = ROOT / "flutter_app" / "windows" / "runner" / "resources" / "app_icon.ico"
    if win_ico.parent.exists():
        master.save(
            win_ico,
            format="ICO",
            sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (256, 256)],
        )

    # macOS AppIcon set
    mac_dir = ROOT / "flutter_app" / "macos" / "Runner" / "Assets.xcassets" / "AppIcon.appiconset"
    if mac_dir.exists():
        for sz in (16, 32, 64, 128, 256, 512, 1024):
            save_resized(master, mac_dir / f"app_icon_{sz}.png", sz)

    print("Generated Cirro icon asset set successfully.")


if __name__ == "__main__":
    main()
