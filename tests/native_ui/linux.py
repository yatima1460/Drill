"""Drive GTK through real X11 input and inspect its public AT-SPI interfaces."""

from collections import deque
from configparser import ConfigParser
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import time


def xdotool(*args):
    return subprocess.check_output(["xdotool", *map(str, args)], text=True, timeout=15).strip()


def bus(address, operation, *args):
    output = subprocess.check_output(
        ["busctl", "--json=short", "--timeout=5", f"--address={address}",
         "--", operation, *map(str, args)],
        text=True, stderr=subprocess.PIPE, timeout=10,
    )
    return json.loads(output)["data"]


def wait(description, read, expected, timeout=30):
    deadline = time.monotonic() + timeout
    while True:
        try:
            actual = read()
        except subprocess.CalledProcessError as error:
            # A row may disappear between its table lookup and name read when
            # a query is replaced. Retry against the new table.
            actual = (error.stderr or str(error)).strip()
        if actual == expected:
            return
        if time.monotonic() >= deadline:
            raise AssertionError(f"{description}: expected {expected!r}, last read {actual!r}")
        time.sleep(0.1)


# Values of the AT-SPI Role enumeration are stable across desktop versions.
# Newer ATK releases call the old "push button" role "button".
ROLE_FRAME = 23
ROLE_BUTTON = 43
ROLE_DIALOG = 16


class Desktop:
    registry = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")

    def __init__(self):
        session = os.environ["DBUS_SESSION_BUS_ADDRESS"]
        self.address, = bus(session, "call", "org.a11y.Bus", "/org/a11y/bus",
                            "org.a11y.Bus", "GetAddress")

    def call(self, node, interface, method, *args):
        result, = bus(self.address, "call", *node, "org.a11y.atspi." + interface, method, *args)
        return result

    def prop(self, node, interface, prop):
        return bus(self.address, "get-property", *node, "org.a11y.atspi." + interface, prop)

    def name(self, node):
        return self.prop(node, "Accessible", "Name")

    def children(self, node):
        return self.call(node, "Accessible", "GetChildren")

    def find(self, root, name, interface, role):
        # Avoid walking cells in a table with thousands of search results.
        pending = deque([root])
        while pending:
            node = pending.popleft()
            label = self.name(node)
            if label == name:
                matches_role = role is None or self.call(node, "Accessible", "GetRole") == role
                matches_interface = not interface or "org.a11y.atspi." + interface in self.call(
                    node, "Accessible", "GetInterfaces")
                if matches_role and matches_interface:
                    return node
            if label != "Search results":
                pending.extend(self.children(node))
        return None

    def widget(self, root, name, interface=None, role=None):
        deadline = time.monotonic() + 20
        last_error = None
        while time.monotonic() < deadline:
            try:
                node = self.find(root, name, interface, role)
                if node:
                    return node
            except subprocess.CalledProcessError as error:
                # GTK can destroy a popup or tooltip while we enumerate its children.
                last_error = (error.stderr or str(error)).strip()
            time.sleep(0.1)
        raise AssertionError(f"Could not find accessible widget {name!r} in {root}; "
                             f"last D-Bus error: {last_error}")

    def click(self, node, count=1):
        x, y, w, h = self.call(node, "Component", "GetExtents", "u", 0)
        assert x >= 0 and y >= 0 and w > 0 and h > 0, (node, (x, y, w, h))
        xdotool("mousemove", x + w // 2, y + h // 2, "click", "--repeat", count, "--delay", 80, 1)


class Window:
    def __init__(self):
        window = xdotool("search", "--sync", "--onlyvisible", "--name", "^Drill$").splitlines()[0]
        xdotool("windowactivate", "--sync", window)
        self.desktop = Desktop()
        self.frame = self.desktop.widget(self.desktop.registry, "Drill", role=ROLE_FRAME)
        self.entry = self.desktop.widget(self.frame, "Search", "EditableText")
        self.table = self.desktop.widget(self.frame, "Search results", "Table")

    def query(self, text):
        self.desktop.click(self.entry)
        xdotool("key", "ctrl+a", "BackSpace")
        if text:
            xdotool("type", "--clearmodifiers", "--", text)

    def row_count(self):
        return self.desktop.prop(self.table, "Table", "NRows")

    def cell(self, row, table=None):
        return self.desktop.call(table or self.table, "Table", "GetAccessibleAt", "ii", row, 0)

    def set_view(self, label):
        self.desktop.click(self.desktop.widget(self.frame, "View"))
        self.desktop.click(self.desktop.widget(self.frame, label))

    def selected(self):
        return self.desktop.call(self.table, "Table", "GetSelectedRows")

    def entry_text(self):
        return self.desktop.call(self.entry, "Text", "GetText", "ii", 0, -1)

    def cell_name(self, row, table=None):
        cell = self.cell(row, table)
        # The name column packs both an icon and a text renderer. GTK3
        # exposes each renderer as a child of the container cell.
        name = self.desktop.name(cell)
        if name:
            return name
        names = (self.desktop.name(child) for child in self.desktop.children(cell))
        return next((text for text in names if text), "")

    def names(self):
        return [self.cell_name(row) for row in range(self.row_count())]

    def open_result(self, name):
        self.query(name)
        wait("matching packaged row", self.names, [name])
        self.desktop.click(self.cell(0), count=2)


def check_views(window, root, first, second):
    api = window.desktop
    window.set_view("Grid")
    grid = api.widget(window.frame, "Search results grid", "Selection")

    def grid_selected():
        item = api.call(grid, "Selection", "GetSelectedChild", "i", 0)
        return api.call(item, "Text", "GetText", "ii", 0, -1)

    wait("selected result in grid", grid_selected, first)
    tiles = api.children(grid)
    assert [api.call(tile, "Text", "GetText", "ii", 0, -1) for tile in tiles] == [second, first]
    grid_positions = [api.call(tile, "Component", "GetExtents", "u", 0)[:2] for tile in tiles]
    assert grid_positions[0][0] < grid_positions[1][0] and grid_positions[0][1] == grid_positions[1][1]

    window.set_view("List")
    wait("list has only a name column", lambda: api.prop(window.table, "Table", "NColumns"), 1)
    wait("selected result in list", window.selected, [1])

    window.set_view("Tree")
    tree = api.widget(window.frame, "Search results tree", "Table")

    def visible_tree_names():
        return [window.cell_name(row, tree) for row in range(api.prop(tree, "Table", "NRows"))]

    def tree_selected():
        rows = api.call(tree, "Table", "GetSelectedRows")
        return [window.cell_name(row, tree) for row in rows]

    wait("selected result in tree", tree_selected, [first])
    names = visible_tree_names()
    assert names.index(root.name) < names.index(second) < names.index(first), names
    # GTK's native disclosure action leaves the selected descendant in place
    # until the branch collapses, unlike clicking the parent label first.
    parent = window.cell(names.index(root.name), tree)
    assert api.call(parent, "Action", "DoAction", "i", 0)
    wait("disclosed tree node can collapse", lambda: first in visible_tree_names(), False)

    window.set_view("Table")
    wait("table restores the hidden tree selection", window.selected, [1])
    window.set_view("Tree")
    wait("view round trip leaves the branch collapsed", lambda: first in visible_tree_names(), False)
    parent = window.cell(visible_tree_names().index(root.name), tree)
    assert api.call(parent, "Action", "DoAction", "i", 0)
    wait("reopened tree restores the selected file", tree_selected, [first])

    window.set_view("Table")
    wait("table restores all columns", lambda: api.prop(window.table, "Table", "NColumns"), 4)
    wait("table retains the sorted selection across views", window.selected, [1])

    header = api.call(window.table, "Table", "GetColumnHeader", "i", 0)
    api.click(header)
    wait("ascending table after the view round trip", window.names, [first, second])
    window.set_view("Tree")
    wait("tree selection survives a change in sibling order", tree_selected, [first])
    wait("tree applies the new sibling order", lambda: visible_tree_names()[-2:], [first, second])

    window.set_view("Table")
    api.click(header)
    wait("descending table restored", window.names, [second, first])
    wait("selection survives restoring table order", window.selected, [1])

    window.set_view("Tree")
    window.query("drill_native_unique*.txt")
    wait("fresh tree starts without a selection", tree_selected, [])
    wait("fresh tree discloses results without input", lambda: visible_tree_names()[-2:], [second, first])
    for key, selected in (
        ("Down", [second]), ("Down", [first]), ("Up", [second]), ("Up", []),
        ("Down", [second]), ("Down", [first]),
    ):
        xdotool("key", key)
        wait(f"search entry {key} crosses only actionable tree results", tree_selected, selected)
    parent = window.cell(visible_tree_names().index(root.name), tree)
    api.click(parent, count=2)
    wait("synthetic folder label can collapse the branch", lambda: first in visible_tree_names(), False)
    window.set_view("Table")
    wait("synthetic folder label preserves the selected result", window.selected, [1])


def check_display_preferences(window, config_path):
    api = window.desktop
    xdotool("key", "ctrl+comma")
    dialog = api.widget(api.registry, "Interface")
    options = {
        "Highlight matching text": "highlight_matches",
        "Right-align Size and Date in a monospaced font": "monospaced_metadata_columns",
    }

    def checked(box):
        # AT-SPI encodes the CHECKED state at bit 4.
        return bool(api.call(box, "Accessible", "GetState")[0] & (1 << 4))

    for label, key in options.items():
        box = api.widget(dialog, label)
        wait(f"{label} defaults on", lambda: checked(box), True)
        api.click(box)
        wait(f"{label} can be disabled", lambda: checked(box), False)
        config = ConfigParser()
        config.read(config_path)
        assert not config.getboolean("Interface", key)
        api.click(box)
        wait(f"{label} can be re-enabled", lambda: checked(box), True)

    api.click(api.widget(dialog, "Close"))
    wait("display preferences preserve the selected row", window.selected, [1])


def check_ai_settings(binary, root, env):
    config = Path(env["XDG_CONFIG_HOME"]) / "drill" / "ai.ini"
    assert not config.exists(), "MCP should require opting in"
    for enabled in (False, True):
        process = subprocess.Popen([binary, "--root", root], env=env)
        try:
            window = Window()
            api = window.desktop
            api.click(api.widget(window.frame, "Settings"))
            api.click(api.widget(window.frame, "AI…"))
            dialog = api.widget(api.registry, "AI", role=ROLE_DIALOG)
            toggle = api.widget(dialog, "Enable MCP server")

            def checked():
                return bool(api.call(toggle, "Accessible", "GetState")[0] & (1 << 4))

            def saved():
                preferences = ConfigParser()
                preferences.read(config)
                return preferences.getboolean("AI", "mcp_enabled", fallback=None)

            wait("MCP preference in a new window", checked, enabled)
            api.click(toggle)
            wait("MCP toggle changes state", checked, not enabled)
            wait("MCP preference is saved", saved, not enabled)
            api.click(api.widget(dialog, "Close"))
            xdotool("key", "Escape")
            assert process.wait(timeout=10) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()


def check_window(root, marker, interface_config):
    window = Window()
    api = window.desktop
    scope = api.widget(window.frame, "Search in", "Selection")
    first = "drill_native_unique_a.txt"
    second = "drill_native_unique_z.txt"
    files = sorted([first, second, "drill_native_unique.md"])

    wait("blank startup results", lambda: sorted(window.names()), files)
    wait("blank startup text", window.entry_text, "")
    status = api.widget(window.frame, "3 results", "Text")

    # Verify initial focus, incremental queries and a glob in the actual entry.
    xdotool("type", "drill_native_unique")
    wait("initial matches", lambda: sorted(window.names()), files)
    xdotool("type", "--", "*.txt")
    wait("glob matches", lambda: api.name(status), "2 results")
    wait("query text", window.entry_text, "drill_native_unique*.txt")
    wait("glob results", lambda: sorted(window.names()), [first, second])

    header = api.call(window.table, "Table", "GetColumnHeader", "i", 0)
    api.click(header)
    wait("ascending names", window.names, [first, second])
    api.click(window.entry)
    xdotool("key", "Down")
    wait("keyboard selection", window.selected, [0])
    api.click(header)
    wait("descending names", window.names, [second, first])
    wait("selection follows file across sort", window.selected, [1])
    check_views(window, root, first, second)
    check_display_preferences(window, interface_config)
    api.click(window.cell(1))
    xdotool("key", "ctrl+c")
    api.click(window.entry)
    xdotool("key", "ctrl+a", "ctrl+v")
    wait("copied path pasted into native entry", window.entry_text, str(root / first))

    # Files and Apps use different sources. Only the registered fixture may
    # be launched by desktop ID. Its Exec writes a marker in this test home.
    window.query("drill_native_unique")
    wait("Files scope", lambda: sorted(window.names()), files)
    api.click(scope)
    xdotool("key", "End", "Return")
    wait("Apps scope", window.names, ["drill_native_unique app"])
    api.click(window.entry)
    xdotool("key", "Down")
    wait("registered app selected", window.selected, [0])
    # Exercise each native activation signal. A held key launches once and its
    # release rearms the next deliberate press. The fixture never takes focus.
    def launches():
        return marker.stat().st_size if marker.exists() else 0

    for control, key in ((window.entry, "Return"), (window.cell(0), "KP_Enter")):
        api.click(control)
        before = launches()
        xdotool("keydown", key)
        try:
            wait("initial app launch", lambda: launches() >= before + 1, True)
            xdotool("keydown", key, "sleep", "1")
        finally:
            xdotool("keyup", key)
        assert launches() == before + 1, f"Holding {key} launched the app repeatedly"
        xdotool("key", key)
        wait("app launch after key release", launches, before + 2)
    api.click(scope)
    xdotool("key", "Home", "Return")
    wait("return to Files", lambda: sorted(window.names()), files)

    api.click(api.widget(window.frame, "Help"))
    api.click(api.widget(window.frame, "Syntax"))
    dialog = api.widget(api.registry, "Search syntax", "Component")
    api.click(api.widget(dialog, "Close"))

    from linux_icons import check_icons
    check_icons(window, root, wait, xdotool)

    # Use the production page size and controls. Each query must leave the
    # previous scan behind, including one that was stopped at its page limit.
    for index in range(10001):
        (root / f"paged-{index:05}.txt").touch()
    browse_count = sum(1 for _ in root.rglob("*"))
    for query, button, expected_count, expected_status in (
        ("", "Continue", browse_count, f"{browse_count} results"),
        ("paged-*", "Stop", 10000, "Stopped · 10000 results"),
    ):
        window.query(query)
        wait("paused search", lambda: api.name(status), "10000 results · More results available",
             timeout=60)
        wait("first page", window.row_count, 10000)
        # The same operation also appears in the Search menu. Select the button
        # by role so a hidden menu item cannot satisfy the test.
        control = api.widget(window.frame, button, role=ROLE_BUTTON)
        if button == "Continue":
            window.set_view("List")
            wait("switching view keeps the scan paused", lambda: api.name(status),
                 "10000 results · More results available")
            # The original scan already delivered this file and must retain
            # its row when resumed, even though a new scan could not find it.
            names = (window.cell_name(index) for index in range(10000))
            delivered = root / next(name for name in names if name.startswith("paged-"))
            delivered.unlink()
        api.click(control)
        wait("search after " + button, lambda: api.name(status), expected_status)
        wait("delivered rows after " + button, window.row_count, expected_count)
        if button == "Continue":
            delivered.touch()
            window.set_view("Table")
        window.query(first)
        wait("replacement count", window.row_count, 1)
        wait("replacement query", window.names, [first])
    xdotool("key", "Escape")


def test(binary):
    with TemporaryDirectory(prefix="drill-native-") as temp:
        home = Path(temp)
        root = home / "files"
        root.mkdir()
        (root / "drill_native_unique.md").write_text("third")
        (root / "drill_native_unique_a.txt").write_text("first")
        (root / "drill_native_unique_z.txt").write_text("second")
        apps = home / "share/applications"
        apps.mkdir(parents=True)
        marker = home / "launched"
        launcher = home / "count-launch"
        launcher.write_text('#!/bin/sh\nprintf x >> "$1"\n')
        launcher.chmod(0o700)
        (apps / "drill-fixture.desktop").write_text(
            "[Desktop Entry]\nType=Application\nName=drill_native_unique app\n"
            f'Exec="{launcher}" "{marker}"\n'
        )
        env = dict(os.environ, XDG_CONFIG_HOME=str(home / "config"),
                   XDG_DATA_HOME=str(apps.parent), LC_ALL="C.UTF-8")
        # Run the pixel assertions against GTK's built-in light palette.
        process = subprocess.Popen([binary, "--root", root], env=dict(env, GTK_THEME="Adwaita"))
        try:
            check_window(root, marker, home / "config/drill/interface.ini")
            assert process.wait(timeout=10) == 0, "Escape must close the application"
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
        from linux_geometry import check_geometry
        check_geometry(binary, root, env, xdotool, wait)
        from linux_search_settings import check_search_settings
        check_search_settings(binary, root, env, Window, xdotool, wait)
        check_ai_settings(binary, home / "pagination", env)


if __name__ == "__main__":
    if sys.argv[1] == "test":
        test(sys.argv[2])
    elif sys.argv[1] == "open":
        Window().open_result(sys.argv[2])
    else:
        raise SystemExit("expected test BINARY or open FILENAME")
