"""Simulated Windows Z3 and a second cooler in the same webview."""
from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright


def check(page):
    errors, requests = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.set_default_timeout(4000)
    page.add_init_script("Object.defineProperty(navigator, 'clipboard', {value: {writeText: async t => window.copied = t}})")
    status = deepcopy(STATUS)
    dev = status["devices"][0]
    dev.update(id="kraken-z3#2", name="Kraken Z3", lcd=dict(width=320, height=320, round=True, frames=False))
    status["devices"] = [dev]
    state = dict(platform="windows", update={}, capture=dict(message="", can_finish=False), config=dict(failsafe_duty=70), status=status, can_start=True)

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=state)
        elif path == "/api/capture/memory":
            step = req.request.post_data_json["step"]
            requests.append(step)
            if requests.count("before") == 1 and step == "before":
                req.fulfill(status=409, json={"error": "LCD check (409): LCD slot 6: HID read failed <test>"})
                return
            state["memory_pending"] = step == "before"
            if step == "before":
                req.fulfill(json={"occupied": 16})
            elif step == "discard":
                req.fulfill(json={})
            else:
                req.fulfill(json={"file": "kraken-z3-memory-123.zip", "comparison": {
                    "occupied_before": 16, "occupied_after": 0, "unchanged_occupied_slots": 0}})
        elif path.startswith("/api/capture/"):
            requests.append(path)
            req.fulfill(json={})
        else:
            serve(req, status)

    page.route("https://camless.test/**", route)
    page.goto("https://camless.test/#lighting")
    page.get_by_text("Only the built-in liquid temperature screen").wait_for()
    assert not page.get_by_text("Web page", exact=True).count()
    assert not page.get_by_text("Frames from a program", exact=True).count()
    page.get_by_role("button", name="Rotate 90°").click()
    page.wait_for_function("document.querySelector('.cam-rot canvas')?.width > 0")
    # Sample both fittings outside the circular screen, in clockwise order.
    def positions():
        return page.locator(".cam-rot canvas").evaluate_all("""cs => cs.map(c => {
          const g = c.getContext('2d'), x = c.width / 2, y = c.height / 2;
          const r = Math.min(x,y)/1.42;
          const a = [0,1,2,3].map(i => {
            const t = i*Math.PI/2, u=Math.cos(t), v=Math.sin(t);
            return g.getImageData(x+r*(1.12*u-.33*v),y+r*(1.12*v+.33*u),1,1).data[3];
          });
          return Math.max(...a) > 0 ? a.indexOf(Math.max(...a)) : -1;
        })""")

    page.wait_for_timeout(150)
    assert positions() == [0, 3, 2, 1], positions()
    page.get_by_role("button", name="Cancel", exact=True).click()
    dev["id"] = "kraken-elite-v2"
    page.evaluate("S.poll()")
    page.get_by_role("button", name="Rotate 90°").click()
    page.wait_for_timeout(150)
    assert positions() == [1, 0, 3, 2], positions()
    page.get_by_role("button", name="Cancel", exact=True).click()
    dev["id"] = "kraken-z3"
    page.goto("https://camless.test/#settings")
    page.evaluate("S.poll()")
    button = page.get_by_role("button", name="Capture NZXT CAM")
    button.click()
    page.get_by_role("button", name="Cancel", exact=True).click()
    assert not requests
    button.click()
    page.get_by_role("button", name="Download and record").click()
    state.update(status=None, service_busy="capturing", capture=dict(message="Recording", can_finish=True))
    page.evaluate("S.poll()")
    assert button.is_disabled()
    page.get_by_role("button", name="Finish capture").click()
    assert requests == ["/api/capture/start", "/api/capture/stop"], requests
    state.update(status=status, service_busy=None, capture=dict(message="Saved kraken-z3-test.zip", can_finish=False))
    page.evaluate("S.poll()")
    assert button.is_enabled()
    assert page.get_by_text("Saved kraken-z3-test.zip").is_visible()
    read = page.get_by_role("button", name="Check LCD memory")
    assert read.is_disabled()
    dev["firmware"] = "5.11.0"
    page.evaluate("S.poll()")
    read.click()
    page.get_by_role("button", name="Cancel", exact=True).click()
    assert len(requests) == 2
    read.click()
    page.get_by_role("button", name="Save first reading").click()
    page.get_by_text("No need to power off.", exact=False).wait_for()
    page.get_by_role("button", name="Copy error").click()
    assert page.evaluate("window.copied") == "Could not save the first reading\nLCD check (409): LCD slot 6: HID read failed <test>"
    assert not page.locator(".cam-report test").count()
    page.get_by_role("button", name="Done", exact=True).click()
    assert not page.get_by_role("button", name="Discard", exact=True).count()
    read.click()
    page.get_by_role("button", name="Save first reading").click()
    page.get_by_text("16 of 16 slots occupied.", exact=False).wait_for()
    page.get_by_role("button", name="Done", exact=True).click()
    page.reload()
    page.get_by_role("button", name="Discard", exact=True).wait_for()
    page.get_by_role("button", name="Compare LCD memory").click()
    page.get_by_role("button", name="I powered off. Compare").click()
    page.get_by_text("kraken-z3-memory-123.zip").wait_for()
    page.get_by_role("button", name="Done", exact=True).click()
    assert requests[2:] == ["before", "before", "after"]
    assert not page.get_by_role("button", name="Discard", exact=True).count()
    assert not errors, errors


def check_web(page):
    errors, requests = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.set_default_timeout(4000)
    status = deepcopy(STATUS)
    dev = status["devices"][0]
    status["devices"] = [dev]
    url = "http://127.0.0.1:30640/"
    web = dict(stage="idle", images=0, url=url, fps_limit=15)
    dev.update(id="kraken-z3", firmware="5.11.0", z3_web=web, lcd=dict(width=320, height=320, round=True, frames=False))
    lcd = dict(device=dev["id"], mode="web", brightness=100, orientation=0, url=url, fps=15)
    state = dict(platform="windows", status=status, config=dict(lcd=[lcd], failsafe_duty=70))

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=state)
        elif path.startswith("/api/lcd/z3-web/"):
            requests.append((path.split("/")[-1], req.request.post_data))
            req.fulfill(json={"ok": True})
        elif path == "/api/config":
            state["config"] = req.request.post_data_json
            req.fulfill(json=dict(config=state["config"]))
        else:
            serve(req, status)

    def button(name):
        return page.get_by_role("button", name=name, exact=True)

    def prompt(name):
        button(name).click()
        dialog = page.get_by_role("dialog")
        dialog.get_by_text("automatically clears and reuses LCD slots", exact=False).wait_for()
        text = dialog.inner_text()
        assert "NZXT CAM" in text and "Flash wear" in text and "previous session" in text
        assert dialog.locator(".body").evaluate("el => el.scrollHeight <= el.clientHeight")
        return dialog.get_by_role("button", name=name, exact=True)

    page.route("https://camless.test/**", route)
    page.goto("https://camless.test/#lighting")
    prompt("Preview on LCD")
    button("Cancel").click()
    assert not requests
    confirm = '{"confirm":true,"replace_slots":true}'
    for action, name in [("preview", "Preview on LCD"), ("live", "Start live updates")]:
        with page.expect_response("**/lcd/z3-web/" + action):
            prompt(name).click()
        web.update(stage="ready" if action == "preview" else "live", images=2, fps=13.5)
        page.evaluate("S.poll()")
    page.get_by_text("13.5 fps confirmed", exact=False).wait_for()
    # Starting with the PC is off, asks first, and goes off with a new address.
    auto = page.get_by_role("switch", name="Start with the PC")
    assert auto.get_attribute("aria-checked") == "false" and auto.is_enabled()
    auto.click()
    dialog = page.get_by_role("dialog")
    assert "Flash wear" in dialog.inner_text() and "no preview" in dialog.inner_text()
    button("Cancel").click()
    assert auto.get_attribute("aria-checked") == "false" and "autostart" not in lcd
    auto.click()
    dialog.get_by_role("button", name="Start with the PC", exact=True).click()
    page.wait_for_function("S.lcdOf('kraken-z3').autostart === true")
    assert auto.get_attribute("aria-checked") == "true"
    address = page.get_by_label("Page address")
    address.fill("http://127.0.0.1:9/other")
    address.press("Tab")
    page.wait_for_function("!('autostart' in S.lcdOf('kraken-z3'))")
    assert auto.get_attribute("aria-checked") == "false"
    address.fill(url)
    address.press("Tab")
    web.update(images=0, fps=0)
    page.evaluate("S.poll()")
    page.get_by_text("Waiting for the page.", exact=False).wait_for()
    assert auto.is_disabled()
    web.update(images=2, fps=13.5)
    page.evaluate("S.poll()")
    page.get_by_text("13.5 fps confirmed", exact=False).wait_for()
    with page.expect_response("**/lcd/z3-web/stop"):
        button("Stop").click()
    assert requests == [("preview", confirm), ("live", confirm), ("stop", '{"confirm":true}')]
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page(device_scale_factor=1.5))
        check_web(browser.new_page(viewport={"width": 900, "height": 560}))
        browser.close()
