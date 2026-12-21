"""Cooling for a Kraken X2, whose pump and fans share the temperatures of their stored
curves (#123). Run with python3 gui/tests/kraken_x2.py."""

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


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page(device_scale_factor=1.5))
        browser.close()
