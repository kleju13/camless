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
    config = dict(failsafe_duty=70)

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
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page(), sys.argv[1] if len(sys.argv) > 1 else None)
        browser.close()
