"""A Kraken X2: its pump and fans share the temperatures of their stored curves (#123),
and its lights are in the pump's head, around and behind the logo (#122).
Run with python3 gui/tests/kraken_x2.py."""

import sys
from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright

KEEPS = "Running the cooler's own curves"
KEEPS_HOW = "Pick a preset above to control it with camless."
DEFAULT = "Running a default curve"


def check(page):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
    status = deepcopy(STATUS)

    def fan(id, name, pump):
        return dict(id=id, name=name, pump=pump, min_duty=50 if pump else 25, device_curves=True, resets_others=True, rpm=900)

    x2 = dict(id="kraken-x2", name="Kraken X2", connected=True, experimental=True, firmware="6.2",
              fans=[fan("pump", "Pump", True), fan("fan", "Radiator fans", False)], lights=[])
    status["devices"] = [x2]
    status["sensors"] = [dict(id="kraken-x2.liquid", name="Liquid", unit="celsius", value=31.0)]
    status["fans"] = []
    status["curves"] = []
    config = dict(failsafe_duty=70)

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows"))
        elif path == "/api/config":
            config.clear()
            config.update(req.request.post_data_json)
            req.fulfill(json=dict(config=config))
        else:
            serve(req, status)

    page.route("https://camless.test/**", route)
    page.set_default_timeout(5000)
    page.goto("https://camless.test/#cooling")
    pump, fans = page.get_by_label("Pump", exact=True), page.get_by_label("Radiator fans", exact=True)
    # Nothing has a preset: the cooler runs its own curves, and both cards say what a preset does.
    pump.get_by_text(KEEPS, exact=True).wait_for()
    fans.get_by_text(KEEPS, exact=True).wait_for()
    assert fans.get_by_text(KEEPS_HOW, exact=False).is_visible()
    assert not config.get("fan"), config
    # A preset for the fans: the pump's card says what the pump runs now.
    with page.expect_response("**/api/config"):
        fans.get_by_role("radio", name="Silent", exact=True).click()
    assert [f["channel"] for f in config["fan"]] == ["kraken-x2/fan"], config
    pump.get_by_text(DEFAULT, exact=True).wait_for()
    fans.get_by_text(KEEPS, exact=True).wait_for(state="hidden")
    assert not errors, errors


def check_lights(page, shots=None):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
    status = deepcopy(STATUS)
    both = ["off", "fixed", "fading", "spectrum-wave", "pulse", "breathing"]
    fan = dict(min_duty=25, device_curves=True, resets_others=True, rpm=900)
    status.update(
        devices=[dict(
            id="kraken-x2", name="Kraken X2", connected=True, verified=True, firmware="6.2",
            fans=[dict(fan, id="pump", name="Pump", pump=True), dict(fan, id="fan", name="Radiator fans", pump=False)],
            lights=[
                dict(id="logo", name="Pump logo", leds=1, accessories=[], modes=both),
                dict(id="ring", name="Pump ring", leds=8, accessories=[], modes=both + ["covering-marquee", "tai-chi", "water-cooler"],
                     own_colors=["water-cooler"], one_way=["tai-chi"]),
            ])],
        fans=[], curves=[],
    )
    config = dict(failsafe_duty=70, light=[
        dict(channel="kraken-x2/logo", mode="fixed", colors=["ff022d"]),
        dict(channel="kraken-x2/ring", mode="spectrum-wave", colors=[]),
    ])

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows"))
        elif path == "/api/config":
            config.clear()
            config.update(req.request.post_data_json)
            req.fulfill(json=dict(config=config))
        else:
            serve(req, status)

    def shot(name):
        if shots:
            page.wait_for_timeout(300)
            page.screenshot(path=f"{shots}/x2-{name}.png", full_page=True)

    def row(name):
        return page.locator(".cam-light-ctl .cam-row").filter(has=page.get_by_text(name, exact=True))

    def pick(effect):
        with page.expect_response("**/api/config"):
            page.locator(".cam-fx").get_by_text(effect, exact=True).click()

    page.route("https://camless.test/**", route)
    page.set_default_timeout(5000)
    # The logo does not light the radiator fans.
    page.goto("https://camless.test/#cooling")
    page.get_by_label("Radiator fans", exact=True).wait_for()
    assert "RGB" not in page.get_by_label("Radiator fans", exact=True).inner_text()
    shot("cooling")

    page.goto("https://camless.test/#lighting")
    caption = page.locator(".cam-light-prev p")
    page.get_by_role("tab", name="Pump logo").click()
    caption.get_by_text("1 LED behind the logo", exact=True).wait_for()
    assert "F120" not in page.locator(".cam-light-prev canvas").get_attribute("aria-label")
    shot("logo")
    # Nothing is plugged in here, so there is nothing to pick.
    page.get_by_role("button", name="Channel settings").click()
    page.get_by_text("Shown in camless only.").wait_for()
    assert page.get_by_text("Plugged in", exact=True).count() == 0
    page.get_by_role("button", name="Done").click()

    page.get_by_role("tab", name="Ring").click()
    caption.get_by_text("8 LEDs around the logo", exact=True).wait_for()
    shot("spectrum")
    # The preview turns as the cooler does: Spectrum Wave the other way round than on
    # other devices, and Tai Chi one way whatever a config from before says.
    same = """([a, b]) => JSON.stringify(S.renderLight(a, 1.7, 8)) === JSON.stringify(S.renderLight(b, 1.7, 8))"""

    def light(dev, mode, backward=False):
        return dict(channel=f"{dev}/ring", mode=mode, colors=["ff0000", "0000ff"], backward=backward)

    for back in (False, True):
        assert page.evaluate(same, [light("kraken-x2", "spectrum-wave", back), light("other", "spectrum-wave", not back)])
        assert not page.evaluate(same, [light("kraken-x2", "spectrum-wave", back), light("other", "spectrum-wave", back)])
        assert page.evaluate(same, [light("kraken-x2", "covering-marquee", back), light("other", "covering-marquee", back)])
    assert page.evaluate(same, [light("kraken-x2", "tai-chi", True), light("kraken-x2", "tai-chi")])
    assert not page.evaluate(same, [light("other", "tai-chi", True), light("other", "tai-chi")])
    # On the logo's one LED the direction is the order of the colors, as its owner saw:
    # red, blue, green, and red, green, blue in reverse.
    order = """(l) => [...Array(100).keys()].map((i) => S.renderLight(l, i / 10, 1)[0])
      .map((c) => 'rgb'[c.indexOf(Math.max(...c))]).filter((x, i, all) => x !== all[i - 1]).join('').slice(0, 3)"""
    logo = dict(channel="kraken-x2/logo", mode="spectrum-wave", colors=[])
    assert page.evaluate(order, logo) == "rbg"
    assert page.evaluate(order, dict(logo, backward=True)) == "rgb"
    # Water Cooler: blue above red, and a bright spot that goes round counterclockwise,
    # one lap in the seconds its owner measured at each speed.
    for speed, lap in dict(slowest=5, slower=4, normal=3, faster=2, fastest=1).items():
        spots = page.evaluate("([l, lap]) => [1, 5, 9, 13, 17].map((n) => S.renderLight(l, lap * n / 16, 8))",
                              [dict(light("kraken-x2", "water-cooler"), speed=speed), lap])
        for leds in spots:
            assert "".join("r" if c[0] > c[2] else "b" for c in leds) == "bbrrrrbb", leds
        assert [max(range(8), key=lambda i: max(leds[i])) for leds in spots] == [7, 5, 3, 1, 7], (speed, spots)
    pick("Tai Chi")
    assert row("Colors").is_visible() and row("Speed").is_visible()
    assert not row("Reverse direction").is_visible()
    shot("tai-chi")
    pick("Water Cooler")
    row("Colors").wait_for(state="hidden")
    assert row("Speed").is_visible() and not row("Reverse direction").is_visible()
    assert row("Brightness").locator("input").is_disabled()
    assert page.get_by_role("tab", name="Ring").locator(".dots").count() == 0
    # The service still wants the colors this effect has elsewhere.
    ring = next(x for x in config["light"] if x["channel"] == "kraken-x2/ring")
    assert ring["mode"] == "water-cooler" and len(ring["colors"]) == 2, ring
    shot("water-cooler")
    pick("Covering Marquee")
    row("Reverse direction").wait_for()
    assert row("Colors").is_visible() and row("Brightness").locator("input").is_enabled()
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page(device_scale_factor=1.5))
        check_lights(browser.new_page(device_scale_factor=1.5), sys.argv[1] if len(sys.argv) > 1 else None)
        browser.close()
