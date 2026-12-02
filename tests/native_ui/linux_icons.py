"""Verify GTK's visible thumbnails and embedded icon preferences."""

from pathlib import Path
import shlex
import shutil
import struct
import subprocess
import zlib


GREEN = bytes((0, 255, 0))
SIDE = 32
EMBEDDED = GREEN * SIDE ** 2


def check_icons(window, root, wait, xdotool):
    source = Path(__file__).resolve()
    tools = source.parents[2] / "tools"
    helper = root.parent / "read-pixels"
    sdk = subprocess.check_output(["pkg-config", "--cflags", "--libs", "gdk-3.0"], text=True)
    subprocess.run(["cc", "-Wall", "-Werror", str(source.with_name("linux_pixels.c")),
                    "-o", helper, *shlex.split(sdk)], check=True)

    pe = "icon-pe32.exe"
    linked = "linked-png.aPpImAgE"
    svg = "direct-svg.AppImage"
    iso = "rock-ridge.AppImage"
    bad_app = "cyclic.aPpImAgE"
    bad_pe = "no-icon.exe"
    bundle_fixtures = source.parent / "fixtures/mac-bundles"
    for name in ("Jade.app", "Carmine.app", "Missing.app"):
        shutil.copytree(bundle_fixtures / name, root / name)
    (root / "ordinary-folder").mkdir()
    app_fixtures = tools / "appimage-icon-wasm/tests/fixtures"
    shutil.copyfile(tools / "exe-icon-wasm/tests/fixtures" / pe, root / pe)
    for name in (linked, svg, iso, bad_app):
        shutil.copyfile(app_fixtures / Path(name).with_suffix(".AppImage"), root / name)
    (root / bad_pe).write_bytes(b"fixture without an icon")
    api = window.desktop

    def query(name):
        window.query(name)
        wait("icon row " + name, window.names, [name])
        # Keep the pointer off the row so GTK's hover state cannot change it.
        xdotool("mousemove", 0, 0)

    def read(x, y, width, height):
        return subprocess.check_output([helper, *map(str, (x, y, width, height))], timeout=5)

    def find_icon():
        # The table's left edge includes the icon column. The accessible cell
        # bounds supply its row's vertical position in actual screen coordinates.
        x, _, _, _ = api.call(window.table, "Component", "GetExtents", "u", 0)
        _, y, _, height = api.call(window.cell(0), "Component", "GetExtents", "u", 0)
        width = 72
        rgb = read(x, y, width, height)
        green = [(i % width, i // width) for i in range(width * height)
                 if rgb[i * 3:i * 3 + 3] == GREEN]
        if len(green) == SIDE ** 2:
            xs, ys = zip(*green)
            if max(xs) - min(xs) == max(ys) - min(ys) == SIDE - 1:
                return (x + min(xs), y + min(ys))
        return None

    query(pe)
    # Establish the icon bounds from its actual decoded colors, never from a
    # theme-specific padding constant. Subsequent queries all use the first row.
    wait("32x32 PE icon", lambda: find_icon() is not None, True)
    x, y = find_icon()

    def pixels():
        return read(x, y, SIDE, SIDE)

    def rendered(name, expected):
        query(name)
        wait("rendered icon " + name, lambda: pixels() == expected, True)

    def fallback(name):
        query(name)
        # A file-type icon has a visible glyph in this theme. A blank cell or
        # leftover opaque green fixture cannot satisfy this check.
        def has_glyph():
            rgb = pixels()
            return len({rgb[i:i+3] for i in range(0, len(rgb), 3)}) > 2 and GREEN * SIDE not in rgb
        wait("visible fallback " + name, has_glyph, True)
        return pixels()

    def toggle(label):
        xdotool("key", "ctrl+comma")
        panel = api.widget(api.registry, "Interface", "Component")
        api.click(api.widget(panel, label))
        api.click(api.widget(panel, "Close"))
        xdotool("mousemove", 0, 0)

    for app in (linked, svg, iso):
        rendered(app, EMBEDDED)
    app_fallback = fallback(bad_app)
    rendered(pe, EMBEDDED)
    exe_fallback = fallback(bad_pe)
    rendered(linked, EMBEDDED)
    toggle("Show AppImage icons")
    # Check the same visible row without reissuing the query so cached artwork
    # has to be invalidated when the setting changes.
    wait("invalidate displayed AppImage", lambda: pixels() == app_fallback, True)
    rendered(pe, EMBEDDED)
    toggle("Show EXE icons")
    wait("invalidate displayed EXE", lambda: pixels() == exe_fallback, True)
    # Bundle icons stay enabled with both executable formats switched off.
    rendered("Carmine.app", bytes((255, 0, 0)) * SIDE ** 2)
    folder_icon = fallback("ordinary-folder")
    rendered("Jade.app", EMBEDDED)
    assert fallback("Missing.app") != folder_icon, "Missing artwork should use an application icon"
    toggle("Show AppImage icons")
    rendered(linked, EMBEDDED)
    rendered(pe, exe_fallback)
    toggle("Show EXE icons")
    wait("restore displayed EXE", lambda: pixels() == EMBEDDED, True)
    jpeg_fixture = tools / "exe-icon-wasm/tests/fixtures/thumbnail-progressive.jpg"
    check_thumbnails(window, root, wait, xdotool, read, jpeg_fixture)


def write_png(path, width, height, color):
    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data +
                struct.pack(">I", zlib.crc32(tag + data)))

    path.write_bytes(b"\x89PNG\r\n\x1a\n" +
                     chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) +
                     chunk(b"IDAT", zlib.compress((b"\x00" + color * width) * height)) +
                     chunk(b"IEND", b""))


def check_thumbnails(window, root, wait, xdotool, read, jpeg_fixture):
    landscape = "wide.PNG"
    jpeg = "preview.JPEG"
    portrait = "preview-portrait-with-a-long-filename-to-exercise-two-lines.png"
    corrupt = "preview-corrupt.png"
    cyan, pink = bytes((0, 231, 211)), bytes((249, 21, 161))
    write_png(root / landscape, 192, 96, cyan)
    write_png(root / portrait, 96, 192, pink)
    shutil.copyfile(jpeg_fixture, root / jpeg)
    (root / corrupt).write_bytes((root / landscape).read_bytes()[:33])
    api = window.desktop

    def image_box(rgb, width, matches):
        points = [(i % width, i // width) for i in range(len(rgb) // 3)
                  if matches(rgb[i * 3:i * 3 + 3])]
        if points:
            xs, ys = zip(*points)
            w, h = max(xs) - min(xs) + 1, max(ys) - min(ys) + 1
            if len(points) == w * h:
                return (min(xs), min(ys), w, h)
        return (0, 0, 0, 0)

    def extents(node):
        return api.call(node, "Component", "GetExtents", "u", 0)

    def check_compact(name, matches, expected):
        wait("compact image row " + name, window.names, [name])

        def compact_size():
            x, _, _, _ = extents(window.table)
            _, y, _, h = extents(window.cell(0))
            return image_box(read(x, y, 42, h), 42, matches)[2:]

        wait("32-point thumbnail in " + name, compact_size, expected)

    def jpeg_pixel(pixel):
        red, green, blue = pixel
        # Accept the red and blue JPEG samples, including the blended seam.
        return green < 30 and red + blue > 215

    window.query(jpeg)
    check_compact(jpeg, jpeg_pixel, (32, 16))
    window.query(landscape)
    check_compact(landscape, cyan.__eq__, (32, 16))
    window.set_view("List")
    window.query(portrait)
    check_compact(portrait, pink.__eq__, (16, 32))
    window.set_view("Grid")
    grid = api.widget(window.frame, "Search results grid", "Selection")

    def tile_names():
        return [api.call(tile, "Text", "GetText", "ii", 0, -1) for tile in api.children(grid)]

    def grid_bounds():
        children = api.children(grid)
        if len(children) != 1:
            return None
        x, y, w, h = extents(children[0])
        if x >= 0 and y >= 0 and 0 < w <= 256 and 0 < h <= 256:
            return (x, y, w, h)
        return None

    def grid_query(name, search=None):
        window.query(search or name)
        xdotool("mousemove", 0, 0)
        wait("grid image row " + name, tile_names, [name])

    def check_grid(name, matches, size, search=None):
        grid_query(name, search)
        painted_bounds = None

        def centered_thumbnail():
            nonlocal painted_bounds
            bounds = grid_bounds()
            if bounds is None:
                return False
            x, y, w, h = bounds
            left, top, width, height = image_box(read(x, y, w, h), w, matches)
            # AT-SPI reports the renderer's layout area. GtkIconView draws
            # item padding outside it, so the artwork starts within y=0…95.
            if ((width, height) == size and abs(2 * left + width - w) <= 2 and
                    abs(2 * top + height - 96) <= 2):
                painted_bounds = bounds
                return True
            return False

        wait("96-point centered aspect-fit thumbnail in " + name, centered_thumbnail, True)
        _, _, w, h = painted_bounds
        assert 140 <= w <= 160 and 128 <= h <= 172, painted_bounds
        return painted_bounds

    def second_line_ink(bounds):
        x, y, w, h = bounds
        offset = (96 + h) // 2
        rgb = read(x, y + offset, w, h - offset)
        rows = (rgb[i:i + w * 3] for i in range(0, len(rgb), w * 3))
        return sum(row[i:i + 3] != row[:3] for row in rows for i in range(0, len(row), 3))

    short = check_grid(landscape, cyan.__eq__, (96, 48))
    short_ink = second_line_ink(short)
    long = check_grid(portrait, pink.__eq__, (48, 96), "preview-portrait*")
    assert short[2:] == long[2:], (
        f"Thumbnail orientation and filename length should preserve tile dimensions: {short}, {long}")
    long_ink = second_line_ink(long)
    assert long_ink > short_ink + 30, (
        f"Long filename should wrap: second-line pixels short={short_ink}, long={long_ink}, "
        f"tile={long}")
    xdotool("key", "Down")

    def selected_label_uses_theme():
        x, y, w, h = long
        # Crop the rounded selection background and keep the label only.
        rgb = read(x + 8, y + 100, w - 16, h - 102)
        pixels = list(zip(rgb[0::3], rgb[1::3], rgb[2::3]))
        blue = sum(b > r + 60 and b > g + 30 for r, g, b in pixels)
        white = sum(min(pixel) > 225 for pixel in pixels)
        return blue > len(pixels) // 2 and white > 30

    wait("selected Grid label uses Adwaita's light text on blue", selected_label_uses_theme, True)
    grid_query(corrupt)
    fallback_bounds = None

    def fallback_size():
        nonlocal fallback_bounds
        fallback_bounds = grid_bounds()
        if fallback_bounds is None:
            return None
        x, y, w, h = fallback_bounds
        if w < 96 or h < 96:
            return None
        rgb = read(x + (w - 96) // 2, y, 96, 96)
        colors = {rgb[i:i + 3] for i in range(0, len(rgb), 3)}
        if len(colors) > 2 and cyan not in colors and pink not in colors:
            return (w, h)
        return None

    try:
        wait("corrupt PNG shows file-type artwork at the same tile size", fallback_size, short[2:])
    except AssertionError as error:
        raise AssertionError(f"{error} (decoded tile {short}, fallback tile {fallback_bounds})") from error
    check_grid(landscape, cyan.__eq__, (96, 48))
    x, y, w, _ = check_grid(jpeg, jpeg_pixel, (96, 48))
    left = read(x + w // 2 - 24, y + 48, 1, 1)
    right = read(x + w // 2 + 24, y + 48, 1, 1)
    assert left[0] > 225 and left[2] < 30 and right[0] < 30 and right[2] > 225, (left, right)
    window.set_view("Table")
    check_compact(jpeg, jpeg_pixel, (32, 16))
    window.query(landscape)
    check_compact(landscape, cyan.__eq__, (32, 16))
