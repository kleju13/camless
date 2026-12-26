"""Simulate the N7 Z390's independent USB headers. Run with python3 gui/tests/n7_z390.py."""

import sys
import time
from copy import deepcopy
from urllib.parse import parse_qs, urlsplit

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


def check_owner_setup(page, shots=None):
    """The setup in #122: the board's USB controller and its fan chip are one board."""
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    status = deepcopy(STATUS)
    usb = [
        dict(id=f"fan{i}", name=f"Fan {i}", pump=False, min_duty=0, connected=i <= 3, read_only=i > 3, rpm=750 if i <= 3 else 0, duty=31)
        for i in range(1, 7)
    ]
    chip = [
        dict(id=f"fan{i}", name={1: "CPU_FAN", 2: "AIO_PUMP"}.get(i, f"Fan {i}"), pump=False, min_duty=0, read_only=True, rpm=2509 if i == 2 else 0)
        for i in range(1, 7)
    ]
    lights = [
        dict(id="led1", name="LED 1", leds=24, accessories=["AER RGB 2 140 mm"] * 5),
        dict(id="led2", name="LED 2", leds=24, accessories=[], empty=True),
        dict(id="led3", name="LED 3", leds=24, accessories=["HUE 2 LED Strip 300 mm"] * 4),
    ]
    status.update(
        devices=[
            dict(id="nzxt-n7-z390", name="NZXT N7 Z390", firmware="1.6.0", connected=True, verified=True, fans=usb, lights=lights),
            dict(id="motherboard-it8625e", name="NZXT N7 Z390 (IT8625E)", connected=True, experimental=True, fans=chip, lights=[]),
        ],
        fans=[], curves=[],
        unsupported=[dict(vid=0x1E71, pid=0x2131, product="NZXT GAMING KEYBOARD")],
    )
    config = dict(failsafe_duty=70, devices=dict(motherboard=True))
    # Speeds the service kept for sensors that are still now.
    ran = {}

    def route(req):
        url = urlsplit(req.request.url)
        if url.path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows", app_version="0.0.0", update={}))
        elif url.path == "/api/history":
            ids = parse_qs(url.query)["ids"][0].split(",")
            series = {i: dict(avg=[ran.get(i, 0)] * 10, max=[ran.get(i, 0)] * 10) for i in ids}
            req.fulfill(json=dict(**{"from": int(time.time()) - 600}, step=60, count=10, series=series))
        else:
            serve(req, status)

    def shot(name):
        if shots:
            page.wait_for_timeout(300)
            page.screenshot(path=f"{shots}/{name}.png", full_page=True)

    page.route("https://camless.test/**", route)
    page.set_default_timeout(6000)
    page.goto("https://camless.test/#cooling")
    page.get_by_text("2,509 RPM, speed only", exact=True).wait_for()
    # One section, and a reading of the chip is not mistaken for the USB fan of that number.
    assert page.locator(".cam-dev").count() == 1
    assert page.locator(".cam-ch").count() == 3
    shown = page.locator(".cam-inactive:visible b")
    assert shown.all_inner_texts() == ["Fan 4", "Fan 5", "Fan 6", "AIO_PUMP"], shown.all_inner_texts()
    # A sensor shows up with its first speed, and stays when that fan stops.
    chip[0].update(rpm=900)
    page.get_by_text("900 RPM, speed only", exact=True).wait_for()
    assert "CPU_FAN" in shown.all_inner_texts()
    chip[0].update(rpm=0)
    page.get_by_text("CPU_FAN 0 RPM, speed only").wait_for()
    assert page.get_by_text("IT8625E").count() == 0
    shot("cooling")

    # The same on Monitoring, where a sensor also shows if it ran in the time on the charts.
    page.goto("https://camless.test/#monitoring")
    page.reload()
    panel = page.locator(".cam-hgrid > *").filter(has=page.get_by_role("heading", name="Fans and pump, RPM"))
    panel.get_by_text("AIO_PUMP").wait_for()
    page.wait_for_timeout(1500)
    text = panel.inner_text()
    assert "CPU_FAN" not in text and "Board sensor" not in text, text
    shot("monitoring")
    ran["motherboard-it8625e/fan1.rpm"] = 700
    page.reload()
    panel.get_by_text("CPU_FAN").wait_for()
    assert "Board sensor" not in panel.inner_text()
    chip[4].update(rpm=640)
    panel.get_by_text("Board sensor 5").wait_for()
    chip[4].update(rpm=0)

    # A three saved when the window counted to three is not a choice against five.
    page.goto("https://camless.test/#lighting")
    page.get_by_role("tab", name="AER RGB 2").wait_for()
    page.evaluate("""() => {
        const p = JSON.parse(localStorage.getItem('camless-prefs') || '{}');
        p.fans = { 'nzxt-n7-z390/led1': { model: 'rgb', size: 140, color: 'white', count: 3 } };
        localStorage.setItem('camless-prefs', JSON.stringify(p));
    }""")
    page.reload()
    caption = page.locator(".cam-light-prev p")
    page.get_by_role("tab", name="AER RGB 2").click()
    caption.get_by_text("5 × AER RGB 2 140 mm, white", exact=True).wait_for()
    shot("fans")
    # Three picked now is one, and says so.
    page.get_by_role("button", name="Channel settings").click()
    page.get_by_role("button", name="Change", exact=True).click()
    page.get_by_role("radio", name="3", exact=True).click()
    page.get_by_role("button", name="Save", exact=True).click()
    caption.get_by_text("3 × AER RGB 2 140 mm, white", exact=True).wait_for()
    page.get_by_role("button", name="Channel settings").click()
    page.get_by_role("button", name="Change", exact=True).click()
    page.get_by_role("button", name="Use what it reports", exact=True).click()
    caption.get_by_text("5 × AER RGB 2 140 mm, black", exact=True).wait_for()
    page.get_by_role("tab", name="LED strip").click()
    caption.get_by_text("4 × LED strip", exact=True).wait_for()
    shot("strips")
    page.get_by_role("tab", name="Channel 2").click()
    caption.get_by_text("Nothing detected on this channel.").wait_for()
    assert "F120" not in caption.inner_text()
    # The effects stay: some accessories have no id.
    page.get_by_text("Breathing", exact=True).wait_for()
    shot("empty")
    # What the person picks by hand counts over the device's answer.
    page.get_by_role("button", name="Channel settings").click()
    page.get_by_role("button", name="Change", exact=True).click()
    page.get_by_role("radio", name="6", exact=True).click()
    shot("dialog")
    page.get_by_role("button", name="Save", exact=True).click()
    caption.get_by_text("6 × F120 RGB, black", exact=True).wait_for()

    page.goto("https://camless.test/#settings")
    page.get_by_text("Also reads fan speeds from the board’s IT8625E chip.").wait_for()
    names = page.locator(".cam-row b, .cam-row .txt").all_inner_texts()
    assert not any(n.startswith("NZXT N7 Z390 (IT8625E)") for n in names), names
    keyboard = page.get_by_text("NZXT GAMING KEYBOARD", exact=True)
    keyboard.wait_for()
    keyboard.scroll_into_view_if_needed()
    shot("settings")
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page())
        check_owner_setup(browser.new_page(), sys.argv[1] if len(sys.argv) > 1 else None)
        browser.close()
