"""Run with python3 gui/tests/monitoring.py after installing Playwright and its Chromium.

Serve the UI and the recorded demo status through Playwright. No service or hardware needed.
"""

import json
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
STATUS = json.loads((HERE / "data/demo-status.json").read_text())


def serve(route, status):
    path = urlsplit(route.request.url).path
    if path == "/api/state":
        route.fulfill(json={"config": {"failsafe_duty": 70}, "status": status, "sandbox": True})
    elif path.startswith("/api/"):
        route.fulfill(body="null", content_type="application/json")
    else:
        route.fulfill(path=HERE.parent / "ui" / (path.lstrip("/") or "index.html"))


def check(page):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    status = STATUS.copy()
    page.route("https://camless.test/**", lambda route: serve(route, status))
    page.goto("https://camless.test/#monitoring")
    page.set_default_timeout(5000)

    def button(name):
        return page.get_by_role("button", name=name, exact=True)

    def click(name):
        button(name).click()

    def heights():
        # Check the CSS box and backing pixels independently. A canvas that sizes
        # its own parent grows on every redraw at scales above 100% (issue #109).
        page.wait_for_function("""() => {
            const plots = [...document.querySelectorAll('.cam-hgrid canvas')];
            return plots.length && plots.every(c => {
                const r = c.getBoundingClientRect();
                return r.height >= 100 && r.height <= 600 &&
                    c.clientHeight === c.parentElement.clientHeight &&
                    c.width === Math.round(r.width * devicePixelRatio) &&
                    c.height === Math.round(r.height * devicePixelRatio);
            });
        }""")
        return page.locator(".cam-hgrid canvas").evaluate_all("cs => cs.map(c => c.clientHeight)")

    # The CPU's speed, asked for in #126, is on the CPU card and has its own chart.
    page.get_by_text("4.85 GHz").first.wait_for()
    assert "4.85 GHz" in page.locator(".cam-hero", has=page.get_by_role("heading", name="CPU")).inner_text()
    assert "CPU speed, GHz" in page.locator(".cam-hgrid h3").all_text_contents()

    # Four charts in a row are narrow enough for borders to change their height, so the
    # layout that Reset goes back to is measured without them.
    page.set_viewport_size({"width": 2560, "height": 1440})
    plain = heights()

    click("Layout")
    page.get_by_role("switch", name="Chart borders").click()
    for width, height in [(900, 560), (1312, 868), (2560, 1440)]:
        page.set_viewport_size({"width": width, "height": height})
        sizes = []
        for name in ("Compact", "Default", "Large"):
            page.get_by_role("radio", name=name).click()
            sizes.append(heights())
        assert all(a < b < c for a, b, c in zip(*sizes)), sizes

    click("Enlarge GPU")
    enlarged = heights()
    page.reload()
    page.wait_for_selector('.cam-hist.bordered[data-size="large"] .cam-hero.big')
    assert heights() == enlarged
    click("Make GPU smaller")
    click("Enlarge CPU")
    click("Layout")
    click("Reset layout")
    page.reload()
    page.wait_for_selector('.cam-hist[data-size="default"]:not(.bordered)')
    assert heights() == plain
    assert not page.locator(".cam-hgrid .big").count()

    # Exercise the actual hit targets, including a move between rows.
    page.set_viewport_size({"width": 1500, "height": 1050})
    click("Layout")
    grid = page.locator(".cam-hgrid")

    def names():
        return grid.locator("h3").all_text_contents()

    original = names()
    button("Move GPU").drag_to(button("Move CPU"))
    assert names()[:2] == ["GPU", "CPU"]
    button("Move Load, %").drag_to(button("Move CPU"))
    assert names()[:3] == ["GPU", "Load, %", "CPU"]
    button("Move CPU").press("ArrowLeft")
    assert names()[:3] == ["GPU", "CPU", "Load, %"]

    def drag(name, dx, dy, cancel=False):
        handle = button(name)
        handle.scroll_into_view_if_needed()
        box = handle.bounding_box()
        x, y = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
        page.mouse.move(x, y)
        page.mouse.down()
        page.mouse.move(x + dx, y + dy, steps=6)
        if cancel:
            page.keyboard.press("Escape")
        page.mouse.up()

    def widths():
        return grid.locator("canvas").evaluate_all("cs => cs.map(c => c.clientWidth)")

    page.get_by_label("Size of CPU", exact=True).select_option("compact")
    page.get_by_label("Size of GPU", exact=True).select_option("large")
    before = heights()
    assert before[0] > before[2] > before[1]
    drag("Adjust CPU height", 0, 57)
    custom = heights()
    assert custom == [before[0], before[1] + 57, *before[2:]]
    drag("Adjust CPU height", 0, -30, cancel=True)
    assert heights() == custom
    w = widths()
    drag("Adjust GPU width", 65, 0)
    changed = widths()
    assert abs(changed[0] - w[0] - 65) <= 1
    assert abs(changed[1] - w[1] + 65) <= 1
    assert changed[2:] == w[2:]
    drag("Adjust GPU width", -30, 0, cancel=True)
    assert widths() == changed

    # Presets respond to the new width. The hand-set height stays in pixels.
    assert heights()[1] == custom[1]
    custom = heights()
    page.get_by_role("radio", name="Compact").click()
    assert heights()[:2] == custom[:2]
    edited = names()
    click("Layout")
    assert not grid.locator(".cam-hgrip").first.is_visible()
    page.reload()
    page.wait_for_selector(".cam-hero")
    assert names() == edited
    assert widths() == changed
    assert heights()[:2] == custom[:2]
    # A missing GPU must not lose its position, width or size during a rebuild.
    status["sensors"] = [s for s in STATUS["sensors"] if not s["id"].startswith("gpu.")]
    button("Enlarge GPU").wait_for(state="detached")
    assert names() == edited[1:]
    status["sensors"] = STATUS["sensors"]
    button("Enlarge GPU").wait_for()
    assert names() == edited
    assert widths() == changed
    assert heights()[:2] == custom[:2]

    click("Layout")
    page.get_by_label("Size of CPU", exact=True).select_option("auto")
    assert heights()[1] != custom[1]
    click("Reset layout")
    assert names() == original
    assert widths() == w
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch()
        check(browser.new_page(device_scale_factor=1.5))
        browser.close()
