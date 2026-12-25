"""The RGB & Fan Controller in #126: the cooler's fans on LED channel 2, fan port 2 empty."""

import sys
from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright


def check(page, shots=None):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    status = deepcopy(STATUS)
    named = {1: ["AER RGB 2 140 mm"] * 3, 2: ["AER RGB 2 120 mm"] * 3, 5: ["AER RGB 2 140 mm"], 6: ["HUE 2 Underglow 300 mm"] * 2}
    fans = [
        dict(id=f"fan{i}", name=f"Fan {i}", pump=False, min_duty=0, connected=i != 2, rpm=0 if i == 2 else 900, duty=40)
        for i in range(1, 4)
    ]
    lights = [dict(id=f"led{i}", name=f"LED {i}", leds=24, accessories=named.get(i, []), empty=i not in named) for i in range(1, 7)]
    dev = "rgb-fan-controller-6"
    status.update(
        devices=[dict(id=dev, name="RGB & Fan Controller (3+6 channels)", firmware="1.7.0", connected=True, verified=True, fans=fans, lights=lights)],
        fans=[], curves=[],
    )
    config = dict(failsafe_duty=70, light=[dict(channel=f"{dev}/led{i}", mode="fixed", colors=["aa00ff"]) for i in range(1, 7)])

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows", app_version="0.0.0", update={}))
        elif path == "/api/config":
            config.clear()
            config.update(req.request.post_data_json)
            req.fulfill(json=dict(config=config))
        else:
            serve(req, status)

    page.route("https://camless.test/**", route)
    page.set_default_timeout(6000)
    page.goto("https://camless.test/#lighting")
    tabs = page.locator(".cam-light-tabs [role=tab]")
    tabs.nth(5).wait_for()
    # A color dot on every channel with something on it, and none on the empty ones.
    assert [tabs.nth(i).locator(".dots").count() for i in range(6)] == [1, 1, 0, 0, 1, 1]
    assert page.locator('.cam-light-tabs [title="No fan detected"]').count() == 0

    def turns(i):
        """Whether the picture of a channel in one still color changes."""
        tabs.nth(i).click()
        page.wait_for_timeout(400)
        data = "document.querySelector('.cam-light-prev canvas').toDataURL()"
        before = page.evaluate(data)
        page.wait_for_timeout(400)
        return page.evaluate(data) != before

    assert [turns(i) for i in range(6)] == [True, True, False, False, True, False]
    # The channels with fans the device names get the colors too; the strip does not.
    tabs.nth(1).click()
    if shots:
        page.screenshot(path=f"{shots}/channel2.png")
    page.evaluate("S.editLight('rgb-fan-controller-6/led2', (x) => { x.colors = ['00ff00']; })")
    page.get_by_role("button", name="Copy to all fans").click()
    page.wait_for_function("S.lightOf('rgb-fan-controller-6/led5').colors[0] === '00ff00'")
    assert page.evaluate("S.lightOf('rgb-fan-controller-6/led6').colors[0]") == "aa00ff"
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page(device_scale_factor=1.5), sys.argv[1] if len(sys.argv) > 1 else None)
        browser.close()
