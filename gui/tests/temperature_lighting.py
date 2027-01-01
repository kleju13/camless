"""Run with python gui/tests/temperature_lighting.py after installing Playwright and Chromium."""

import sys
from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright


def check(page, screenshot=None):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    status = deepcopy(STATUS)
    dev = "kraken-x3-2014"
    status.update(
        devices=[dict(id=dev, name="Kraken X3", connected=True, firmware="2.1.0", fans=[], lights=[
            dict(id="ring", name="Pump ring", leds=8, accessories=[]),
            dict(id="logo", name="Pump logo", leds=1, accessories=[]),
            dict(id="rgb", name="RGB header", leds=24, accessories=[]),
        ])],
        sensors=[dict(id=k, name=k, unit="celsius", value=v)
                 for k, v in [("cpu.temp", 55), ("gpu.temp", 50), (dev + ".liquid", 35)]],
        fans=[], curves=[],
    )
    # A controller with explicit capabilities, no coolant sensor of its own
    # and a second port which cannot take a fixed color.
    status["devices"].append(dict(
        id="test-hub", name="Test RGB hub", connected=True, firmware="1.0", fans=[], lights=[
            dict(id="led1", name="LED 1", leds=24, accessories=["AER RGB 2 120 mm"], modes=["off", "fixed"]),
            dict(id="led2", name="LED 2", leds=24, accessories=[], modes=["off"]),
        ]))
    hub = status["devices"][-1]
    hub["lights"].append(dict(id="led3", name="LED 3", leds=24, accessories=["AER RGB 2 140 mm"]))
    original = dict(channel="test-hub/led3", mode="temperature", sensor="gpu.temp",
                    temperatures=[25, 75], colors=["001122", "ffeecc"])
    config = dict(failsafe_duty=70, light=[deepcopy(original)])

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows"))
        elif path == "/api/config":
            config.update(req.request.post_data_json)
            req.fulfill(json=dict(config=config))
        else:
            serve(req, status)

    def light(zone):
        return next(x for x in config["light"] if x["channel"] == dev + "/" + zone)

    page.route("https://camless.test/**", route)
    page.set_default_timeout(5000)
    page.goto("https://camless.test/#lighting")
    for tab, zone, sensor in [("Ring", "ring", "cpu.temp"), ("Pump logo", "logo", dev + ".liquid"),
                              ("RGB connector", "rgb", "gpu.temp")]:
        page.get_by_role("tab", name=tab).click()
        with page.expect_response("**/api/config"):
            page.locator(".cam-fx [data-v=temperature]").click()
        assert light(zone)["sensor"] == sensor
        assert len(light(zone)["colors"]) == len(light(zone)["temperatures"]) == 5

    assert page.evaluate("S.renderLight(S.lightOf('kraken-x3-2014/ring'), 0, 1)[0]") == [23, 214, 130]
    page.get_by_role("tab", name="Ring").click()
    if screenshot:
        page.locator('.cam-thermal [data-v="cpu.temp"][aria-checked=true]').wait_for()
        page.locator(".cam-light").screenshot(path=screenshot)
    with page.expect_response("**/api/config"):
        page.locator('.cam-thermal [data-v="gpu.temp"]').click()
        page.get_by_text("+ Add point", exact=True).click()
        page.get_by_label("Temperature 1", exact=True).fill("30")
        page.keyboard.press("Tab")
        page.locator(".thermal-grid input[type=color]").first.fill("#abcdef")
    ring = light("ring")
    assert ring["sensor"] == "gpu.temp" and ring["temperatures"][0] == 30
    assert ring["colors"][0] == "abcdef" and len(ring["temperatures"]) == 6
    assert light("logo")["sensor"] == dev + ".liquid"
    with page.expect_response("**/api/config"):
        page.get_by_label("Remove point 2", exact=True).click()
    assert len(light("ring")["temperatures"]) == len(light("ring")["colors"]) == 5
    with page.expect_response("**/api/config"):
        page.locator(".cam-fx [data-v=fixed]").click()
    assert "sensor" not in light("ring") and "temperatures" not in light("ring")
    page.locator(".cam-devpick button").last.click()
    tabs = page.locator(".cam-light-tabs [role=tab]")
    tabs.nth(0).click()
    with page.expect_response("**/api/config"):
        page.locator(".cam-fx [data-v=temperature]").click()
        page.locator('.cam-thermal [data-v="kraken-x3-2014.liquid"]').click()
    port = next(x for x in config["light"] if x["channel"] == "test-hub/led1")
    assert port["sensor"] == "kraken-x3-2014.liquid"
    assert port["temperatures"] == [28, 35, 40, 45, 50]
    assert page.locator('.cam-thermal [data-v="test-hub.liquid"]').count() == 0
    if screenshot:
        page.locator(".cam-light").screenshot(path=screenshot + ".hub.png")
    # Undo must update an open destination editor even when the effect stays Temperature.
    with page.expect_response("**/api/config"):
        page.get_by_role("button", name="Copy to all fans").click()
    tabs.nth(2).click()
    points = page.locator(".thermal-grid input[type=number]")
    assert points.count() == 5
    with page.expect_response("**/api/config"):
        page.locator(".cam-light-all").click()
    assert points.count() == 2
    assert points.first.input_value() == "25"
    assert page.locator(".thermal-grid input[type=color]").first.input_value() == "#001122"
    assert page.locator('.cam-thermal [data-v="gpu.temp"]').get_attribute("aria-checked") == "true"
    assert next(x for x in config["light"] if x["channel"] == original["channel"]) == original

    # Display units change independently of the whole Celsius values stored in the profile.
    page.evaluate("K.setPref('unit', 'f')")
    assert page.locator(".thermal-live").inner_text() == "122.0°F"
    assert page.locator(".thermal-grid span").first.inner_text() == "°F"
    assert float(points.first.input_value()) == 77
    assert float(points.first.get_attribute("min")) == 32
    assert float(points.first.get_attribute("max")) == 165.2
    with page.expect_response("**/api/config"):
        points.first.fill("80")
        points.first.press("Tab")
    assert float(points.first.input_value()) == 80.6
    assert next(x for x in config["light"] if x["channel"] == original["channel"])["temperatures"] == [27, 75]
    page.evaluate("K.setPref('unit', 'c')")
    assert points.first.input_value() == "27"
    assert page.locator(".thermal-live").inner_text() == "50.0°C"
    tabs.nth(1).click()
    assert page.locator(".cam-fx [data-v=temperature]").count() == 0
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page(), sys.argv[1] if len(sys.argv) > 1 else None)
        browser.close()
