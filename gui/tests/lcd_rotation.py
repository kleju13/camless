"""Screen rotation with a simulated Kraken and config store. No hardware needed."""
from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright


def check(page, z3=False):
    errors, writes = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(4000)
    status = deepcopy(STATUS)
    dev = status["devices"][0]
    status["devices"] = [dev]
    dev["lcd"]["frames"] = not z3
    if z3:
        dev.update(id="kraken-z3", lcd=dict(width=320, height=320, round=True, frames=False),
                   z3_web=dict(stage="idle", images=0, fps_limit=15))
    lcd = dict(device=dev["id"], mode="web", orientation=90, brightness=100, fps=15, url="http://127.0.0.1:30640/")
    state = dict(platform="windows", status=status, config=dict(lcd=[lcd], failsafe_duty=70))

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=state)
        elif path == "/api/config" and req.request.method == "PUT":
            state["config"] = req.request.post_data_json
            writes.append(state["config"]["lcd"][0])
            req.fulfill(json={"config": state["config"]})
        else:
            serve(req, status)

    page.route("https://camless.test/**", route)
    page.goto("https://camless.test/#lighting")
    rotate = page.get_by_role("button", name="Rotate", exact=True)
    field = page.get_by_label("Rotation in degrees")
    slider = page.get_by_role("slider", name="Screen angle")
    save = page.get_by_role("button", name="Save", exact=True)
    cancel = page.get_by_role("button", name="Cancel", exact=True)
    rotate.click()
    assert field.input_value() == "90"
    assert page.locator(".cam-modal .body").evaluate("el => el.scrollHeight <= el.clientHeight")
    for bad in ["", "-1", "37.65", "360", "12e1"]:
        field.fill(bad)
        assert save.is_disabled()
    field.fill("37,6")
    assert slider.input_value() == "37.6" and save.is_enabled()
    slider.press("ArrowRight")
    assert field.input_value() == "37.7"
    field.press("ArrowDown")
    assert field.input_value() == "37.6"
    cancel.click()
    assert page.evaluate("S.config.lcd[0].orientation") == 90 and not writes
    rotate.click()
    field.fill("37.6")
    with page.expect_response("**/api/config"):
        save.click()
    assert writes[-1]["orientation"] == 37.6
    page.reload()
    page.get_by_text("37.6°", exact=True).first.wait_for()
    page.get_by_role("radio", name="Liquid temperature").click()
    page.get_by_role("button", name="Rotate 90°").click()
    assert not field.count()
    assert page.get_by_role("radio", name="0°", exact=True).is_checked()
    cancel.click()
    page.get_by_role("radio", name="Web page (experimental)" if z3 else "Frames from a program").click()
    rotate.click()
    assert field.input_value() == "37.6"
    field.fill("359.9")
    field.press("ArrowUp")
    assert field.input_value() == "0"
    page.get_by_role("radio", name="270°").click()
    assert field.input_value() == slider.input_value() == "270"
    save.click()
    assert page.evaluate("S.config.lcd[0].orientation") == 270
    if not z3:
        refused_frame(page, dev)
        drawn_liquid(page, dev)
    assert not errors, errors


def refused_frame(page, dev):
    """The app says why the cooler did not take a picture (#136), until it takes one."""
    why = page.get_by_text("The cooler did not take the last picture: the cooler refused the frame (code 0x04).")
    dev["web"] = dict(url="http://127.0.0.1:30640/", browser="Edge", fps=0, error=None, background_frames=0)
    dev["lcd_error"] = "the cooler refused the frame (code 0x04)"
    for mode in ["Frames from a program", "Web page"]:
        page.get_by_role("radio", name=mode, exact=True).click()
        why.wait_for()
        assert why.evaluate("el => getComputedStyle(el).color") == "rgb(255, 59, 47)"
    page.get_by_role("radio", name="Liquid temperature").click()
    why.wait_for(state="hidden")
    page.get_by_role("radio", name="Web page", exact=True).click()
    why.wait_for()
    del dev["lcd_error"]
    why.wait_for(state="detached")


def drawn_liquid(page, dev):
    """A cooler that cannot show its own liquid screen again gets it from camless (#136)."""
    own = page.get_by_text("The cooler draws this screen itself")
    drawn = page.get_by_text("The camless service draws this screen")
    page.get_by_role("radio", name="Liquid temperature").click()
    own.wait_for()
    assert page.get_by_text("Liquid temperature, drawn by the cooler").count() == 1
    dev["lcd"]["draws_liquid"] = True
    drawn.wait_for()
    page.get_by_role("radio", name="Frames from a program").click()
    page.get_by_text("the screen goes back to the liquid temperature.").wait_for()
    page.get_by_role("radio", name="Liquid temperature").click()
    page.get_by_text("Liquid temperature, drawn by camless").wait_for()
    dev["lcd_error"] = "no answer"
    page.get_by_text("The cooler did not take the last picture: no answer.").wait_for()
    del dev["lcd_error"], dev["lcd"]["draws_liquid"]


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        check(browser.new_page(device_scale_factor=1.5))
        check(browser.new_page(viewport={"width": 900, "height": 560}), z3=True)
        browser.close()
