"""Exercise the GTK Search preferences against a small isolated file search."""

from configparser import ConfigParser
from contextlib import contextmanager
from pathlib import Path
import subprocess


# Stable AT-SPI role ID for a dialog.
ROLE_DIALOG = 16


def check_search_settings(binary, root, env, Window, xdotool, wait):
    root = root.parent / "pagination"
    root.mkdir()
    for index in range(5):
        (root / f"result-{index}.txt").touch()
    config = Path(env["XDG_CONFIG_HOME"]) / "drill" / "search.ini"
    config.parent.mkdir(parents=True, exist_ok=True)
    config.write_text("[Search]\nlimit_results=yes\nresults_per_page=4294967296\n")

    @contextmanager
    def running():
        process = subprocess.Popen([binary, "--root", root], env=env)
        try:
            yield Window()
            xdotool("key", "Escape")
            assert process.wait(timeout=10) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()

    def open_settings(window):
        api = window.desktop
        api.click(api.widget(window.frame, "Settings"))
        api.click(api.widget(window.frame, "Search…"))
        dialog = api.widget(api.registry, "Search", role=ROLE_DIALOG)
        return (api, api.widget(dialog, "Pause after a page of results"),
                api.widget(dialog, "Results per page", "EditableText"), api.widget(dialog, "Close"))

    def edit(api, spin, value):
        x, y, _, height = api.call(spin, "Component", "GetExtents", "u", 0)
        xdotool("mousemove", x + 12, y + height // 2, "click", 1)
        xdotool("key", "ctrl+a")
        xdotool("type", "--", value)
        xdotool("key", "Return")

    def saved():
        parsed = ConfigParser()
        parsed.read(config)
        if not parsed.has_section("Search"):
            return None
        return parsed.getboolean("Search", "limit_results"), parsed.getint("Search", "results_per_page")

    with running() as window:
        wait("invalid preference falls back to default", window.row_count, 5)
        api, _, spin, close = open_settings(window)

        def text():
            return api.call(spin, "Text", "GetText", "ii", 0, -1)

        wait("default page-size control", text, "10000")
        edit(api, spin, "0")
        wait("invalid edit restores the last valid size", text, "10000")
        edit(api, spin, "2")
        wait("enabled page size is saved", saved, (True, 2))
        api.click(close)
        wait("changing the page size retains delivered rows", window.row_count, 5)

    with running() as window:
        wait("restored size pauses the first scan", window.row_count, 2)
        window.desktop.widget(window.frame, "2 results · More results available", "Text")
        delivered = root / window.cell_name(0)
        delivered.unlink()
        api, toggle, _, close = open_settings(window)
        api.click(toggle)
        wait("disabling pagination retains the page size", saved, (False, 2))
        api.click(close)
        wait("disabling pagination resumes the current scan", window.row_count, 5)
        assert delivered.name in window.names(), "Disabling pagination dropped a delivered row"
        delivered.touch()

    with running() as window:
        wait("disabling pagination survives a restart", window.row_count, 5)
        api, toggle, _, close = open_settings(window)
        api.click(toggle)
        wait("re-enabling pagination restores the remembered size", saved, (True, 2))
        api.click(close)
