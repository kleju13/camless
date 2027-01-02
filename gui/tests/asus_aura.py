"""Run with python gui/tests/asus_aura.py and Playwright Chromium. No hardware needed."""

from copy import deepcopy
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

from monitoring import STATUS, serve

ZONES = [
    ("onboard", "Onboard LEDs", 3),
    ("rgb1", "RGB 1 · 12 V", 1),
    ("rgb2", "RGB 2 · 12 V", 1),
    ("argb1", "ARGB Header 1 · 5 V", 8),
]
status = deepcopy(STATUS)
lights = [dict(id=k, name=name, leds=n, accessories=[]) for k, name, n in ZONES]
board = dict(id="asus-aura", name="ASUS Aura · B550M-PLUS", connected=True,
             experimental=True, fans=[], lights=lights)
status.update(devices=[board], fans=[], curves=[])
config = dict(failsafe_duty=70, devices=dict(asus_argb=8), light=[])


def route(req):
    path = urlsplit(req.request.url).path
    if path == "/api/state":
        req.fulfill(json=dict(config=config, status=status, sandbox=True))
    elif path == "/api/config":
        config.update(req.request.post_data_json)
        req.fulfill(json=dict(config=config))
    else:
        serve(req, status)


with sync_playwright() as pw:
    browser = pw.chromium.launch()
    page = browser.new_page(viewport=dict(width=1220, height=800))
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.route("https://camless.test/**", route)
    page.set_default_timeout(4000)
    page.goto("https://camless.test/#lighting")
    tabs = page.locator(".cam-light-tabs [role=tab]")
    tabs.nth(3).wait_for()
    assert tabs.count() == 4
    effects = page.locator(".cam-fx [data-v]")
    for i, (key, name, count) in enumerate(ZONES):
        tabs.nth(i).click()
        modes = effects.evaluate_all("els => els.map(el => el.dataset.v)")
        assert set(modes) >= {
            "off", "", "fixed", "breathing", "fading", "pulse", "candle",
            "covering-marquee", "spectrum-wave", "rainbow-flow", "super-rainbow",
            "rainbow-pulse", "tai-chi", "water-cooler",
        }
        for mode in modes:
            page.locator(f'.cam-fx [data-v="{mode}"]').click()
            assert page.evaluate(
                """([key, n]) => {
                    const pixels = S.renderLight(S.lightOf("asus-aura/" + key), 1.25, n);
                    return pixels.length === n && pixels.flat().every(Number.isFinite);
                }""", [key, count])
        page.locator('.cam-fx [data-v="rainbow-flow"]').click()
    field = page.get_by_label("ARGB LED count")
    for n in (-1, 501, 1.5):
        field.fill(str(n))
        assert not field.evaluate("el => el.checkValidity()")
    for n in (0, 500, 8):
        field.fill(str(n))
        with page.expect_response("**/api/config"):
            field.press("Enter")
        assert config["devices"]["asus_argb"] == n
        assert field.input_value() == str(n)
        assert effects.count() == len(modes)
    # The length editor must remain reachable while the SDK reconnects.
    board.update(connected=False, lights=[])
    config["devices"]["asus_argb"] = 0
    page.reload()
    page.get_by_role("tab", name="ARGB Header 1", exact=False).click()
    assert field.input_value() == "0"
    assert not errors, errors
    browser.close()
