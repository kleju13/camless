"""Simulate the N7 Z390's independent USB headers. Run with python3 gui/tests/n7_z390.py."""

from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright


def check(page):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    status = deepcopy(STATUS)
    fans = [
        dict(id=f"fan{i}", name=f"Fan {i}", pump=False, min_duty=0, connected=False, read_only=True, rpm=0, duty=50)
        for i in range(1, 7)
    ]
    lights = [dict(id=f"led{i}", name=f"LED {i}", leds=24, accessories=[]) for i in range(1, 4)]
    board = dict(id="nzxt-n7-z390", name="NZXT N7 Z390", connected=True, experimental=True, fans=fans, lights=lights)
    status.update(devices=[board], fans=[], curves=[])
    config = dict(failsafe_duty=70)

    def route(req):
        if urlsplit(req.request.url).path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows", app_version="0.0.0", update={}))
        else:
            serve(req, status)

    page.route("https://camless.test/**", route)
    page.set_default_timeout(6000)
    page.goto("https://camless.test/#cooling")
    page.get_by_text("no fan found", exact=True).first.wait_for()
    cards = page.locator(".cam-ch")
    assert cards.count() == 0
    fans[5].update(connected=True, read_only=False, rpm=1530, duty=65)
    cards.wait_for()
    assert "Fan 6" in cards.inner_text()
    assert page.get_by_role("button", name="Scan the headers").count() == 0
    # Loss of reports pauses control. Keep the assigned curve accessible.
    config.update(curve=[dict(name="Hold", kind="fixed", duty=65)], fan=[dict(channel="nzxt-n7-z390/fan6", curve="Hold")])
    fans[5].update(connected=None, read_only=True, rpm=None, duty=None)
    page.reload()
    cards.get_by_text("Speed only: camless cannot set this header", exact=True).wait_for()
    # Fan 1 is empty. RGB header 1 is still a usable, independent output.
    page.goto("https://camless.test/#lighting")
    for i in range(1, 4):
        page.get_by_text(f"Channel {i}", exact=True).first.wait_for()
    assert page.locator('.cam-light-tabs [title="No fan detected"]').count() == 0
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page())
        browser.close()
