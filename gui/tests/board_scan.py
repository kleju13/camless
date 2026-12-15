"""The scan of a motherboard's fan headers on a simulated Windows board. Run with python3 gui/tests/board_scan.py."""

from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright

BOARD = "motherboard-nct6798d"


def check(page):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
    status = deepcopy(STATUS)
    fans = [
        dict(id="fan1", name="Fan 1", pump=False, min_duty=0, rpm=1480, duty=60, needs_scan=True),
        dict(id="fan2", name="Fan 2", pump=False, min_duty=0, rpm=0, duty=60, needs_scan=True),
        dict(id="fan3", name="Fan 3", pump=False, min_duty=0, rpm=2900, duty=None, read_only=True),
    ]
    status["devices"] = [dict(id=BOARD, name="Example Z790 (NCT6798D)", connected=True, experimental=True, fans=fans, lights=[])]
    status["fans"] = []
    status["curves"] = []
    config = dict(failsafe_duty=70, devices=dict(motherboard=True))
    asked = []

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows", app_version="0.0.0", update={}))
        elif path == "/api/config":
            config.update(req.request.post_data_json)
            req.fulfill(json=dict(config=config))
        elif path == "/api/board/scan":
            ask = req.request.post_data_json
            asked.append(ask)
            if ask.get("stop"):
                status["header_scan"] = dict(device=BOARD, channel=None, duty=None, done=0, of=2, running=False, error="stopped")
            else:
                status["header_scan"] = dict(device=BOARD, channel="fan1", duty=100, done=0, of=2, running=True, error=None)
            req.fulfill(json={})
        else:
            serve(req, status)

    page.route("https://camless.test/**", route)
    page.set_default_timeout(5000)

    # The cards say why a header takes no curve yet.
    page.goto("https://camless.test/#cooling")
    page.get_by_text("Not scanned yet: the BIOS runs this header", exact=True).first.wait_for()
    # The card's link opens the scan.
    page.get_by_role("button", name="Scan the headers").first.click()
    page.get_by_role("dialog").get_by_text("No fan is stopped", exact=False).wait_for()
    page.get_by_role("dialog").get_by_role("button", name="Close", exact=True).last.click()
    # A preset does nothing before a scan, so the card points at the scan instead.
    assert page.get_by_text("Pick a preset to control it", exact=False).count() == 0
    assert page.get_by_role("button", name="Scan the headers").count() == 2
    # A header camless only reads has no card, only its speed.
    page.get_by_text("2,900 RPM, speed only", exact=True).wait_for()
    assert page.locator(".cam-ch").count() == 2

    page.goto("https://camless.test/#settings")
    row = page.locator(".cam-row", has_text="Fan headers: Example Z790 (NCT6798D)")
    row.get_by_text("Not scanned yet.", exact=False).wait_for()
    row.get_by_role("button", name="Scan…").click()
    dialog = page.get_by_role("dialog")
    dialog.get_by_text("No fan is stopped", exact=False).wait_for()
    dialog.get_by_text("About 24 seconds", exact=False).wait_for()
    assert dialog.locator("tbody tr").count() == 3
    assert dialog.locator("tbody tr").nth(2).locator("td").nth(3).inner_text() == "Speed only"

    dialog.get_by_role("button", name="Start scan", exact=True).click()
    dialog.get_by_text("Running at 100%…", exact=True).wait_for()
    dialog.get_by_text("Header 1 of 2.", exact=False).wait_for()
    assert asked == [dict(device=BOARD)]
    assert dialog.locator("tbody tr.on td").first.inner_text() == "Fan 1"
    row.get_by_text("Scanning: header 1 of 2.", exact=True).wait_for()

    # The second header, at half.
    status["header_scan"].update(channel="fan2", duty=50, done=1)
    dialog.get_by_text("Running at 50%…", exact=True).wait_for()
    dialog.get_by_text("Header 2 of 2.", exact=False).wait_for()

    # Stop asks the service to end it, and what it says shows.
    dialog.get_by_role("button", name="Stop", exact=True).click()
    dialog.get_by_text("The scan ended early and kept nothing: stopped.", exact=True).wait_for()
    assert asked[-1] == dict(stop=True)

    # A scan that ran to its end.
    dialog.get_by_role("button", name="Start scan", exact=True).click()
    dialog.get_by_text("Running at 100%…", exact=True).wait_for()
    fans[0]["scan"] = dict(moved=True, full_rpm=1480, half_rpm=820)
    fans[1]["scan"] = dict(moved=False, full_rpm=0, half_rpm=0)
    status["header_scan"] = dict(device=BOARD, channel=None, duty=None, done=2, of=2, running=False, error=None)
    dialog.get_by_text("Follows: 1,480 RPM at 100%, 820 at 50%", exact=True).wait_for()
    dialog.get_by_text("No fan followed (0 RPM at 100%, 0 at 50%)", exact=True).wait_for()
    dialog.get_by_text("Done.", exact=False).wait_for()
    dialog.get_by_role("button", name="Scan again", exact=True).wait_for()
    dialog.get_by_role("button", name="Close", exact=True).last.click()
    row.get_by_text("A fan followed 1 of 2 headers in the last scan.", exact=False).wait_for()

    # A header no fan followed has no card: an empty one says so, one with a reading shows it.
    page.goto("https://camless.test/#cooling")
    page.get_by_text("no fan found", exact=True).wait_for()
    assert page.locator(".cam-ch").count() == 1
    assert page.get_by_text("Not scanned yet: the BIOS runs this header", exact=True).count() == 0
    fans[1]["rpm"] = 1900
    page.get_by_text("1,900 RPM, run by the BIOS", exact=True).wait_for()

    # A card goes when its owner hides it, and Show brings it back.
    page.get_by_role("button", name="Fan 1 settings").click()
    page.get_by_role("dialog").get_by_role("button", name="Hide", exact=True).click()
    page.get_by_text("Fan 1 is hidden.", exact=False).wait_for()
    page.locator(".cam-inactive", has_text="Fan 1 hidden").wait_for()
    assert page.locator(".cam-ch").count() == 0
    page.reload()
    page.locator(".cam-inactive", has_text="Fan 1 hidden").get_by_role("button", name="Show").click()
    page.locator(".cam-ch").wait_for()
    assert page.locator(".cam-inactive", has_text="hidden").count() == 0

    # A header that lost its fan keeps its card while it has a curve, so the curve can be taken off.
    config["curve"] = [dict(name="Hold", kind="fixed", duty=60)]
    config["fan"] = [dict(channel=f"{BOARD}/fan2", curve="Hold")]
    page.reload()
    page.get_by_text("No fan followed in the scan: the BIOS runs this header", exact=True).wait_for()
    assert page.locator(".cam-ch").count() == 2
    assert page.get_by_text("run by the BIOS", exact=False).count() == 0
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        page = browser.new_page(device_scale_factor=1.5)
        check(page)
        page.close()
        browser.close()
