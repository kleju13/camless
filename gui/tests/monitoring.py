"""Run with python3 gui/tests/monitoring.py after installing Playwright and its Chromium.

Serve the UI and the recorded demo status through Playwright. No service or hardware needed.
"""

import json
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
STATUS = json.loads((HERE / "data/demo-status.json").read_text())


def serve(route):
    path = urlsplit(route.request.url).path
    if path == "/api/state":
        route.fulfill(json={"config": {}, "status": STATUS, "sandbox": True})
    elif path.startswith("/api/"):
        route.fulfill(body="null", content_type="application/json")
    else:
        route.fulfill(path=HERE.parent / "ui" / (path.lstrip("/") or "index.html"))


def check(page):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.route("https://camless.test/**", serve)
    page.goto("https://camless.test/#monitoring")
    page.set_default_timeout(5000)

    def click(name):
        page.get_by_role("button", name=name, exact=True).click()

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
    assert heights() == sizes[1]
    assert not page.locator(".cam-hgrid .big").count()
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch()
        check(browser.new_page(device_scale_factor=1.5))
        browser.close()
