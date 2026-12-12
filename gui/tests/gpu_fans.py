"""Cooling with simulated Windows GPU feedback. Run with python3 gui/tests/gpu_fans.py."""

from copy import deepcopy
from urllib.parse import urlsplit

from monitoring import STATUS, serve, sync_playwright


def check(page, device):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
    status = deepcopy(STATUS)
    fan = dict(id="fan1", name="GPU fans", pump=False, min_duty=30, rpm=0, duty=0,
               gpu_control=dict(manual=False, target=0, paused=False, retried=False, reset_failed=False))
    status["devices"] = [dict(id=device, name="Test GPU", connected=True, experimental=True, fans=[fan], lights=[])]
    channel = device + "/fan1"
    status["fans"] = [dict(channel=channel, duty=55, failsafe=False)]
    status["curves"] = [dict(name="GPU", duty=55)]
    config = dict(failsafe_duty=70, devices=dict(gpu=True), fan=[dict(channel=channel, curve="GPU")],
                  curve=[dict(kind="fixed", name="GPU", duty=55)])

    def route(req):
        path = urlsplit(req.request.url).path
        if path == "/api/state":
            req.fulfill(json=dict(config=config, status=status, sandbox=True, platform="windows"))
        elif path == "/api/config":
            config.update(req.request.post_data_json)
            req.fulfill(json=dict(config=config))
        else:
            serve(req, status)

    page.route("https://camless.test/**", route)
    page.set_default_timeout(5000)
    page.goto("https://camless.test/#cooling")
    page.get_by_text("Requested 55%", exact=True).wait_for()
    assert page.locator(".cam-ch-live .duty b").inner_text() == "0"
    gpu = fan["gpu_control"]
    gpu.update(retried=True, paused=True)
    page.get_by_text("Control paused · GPU automatic", exact=True).wait_for()
    page.get_by_text("The card did not hold", exact=False).wait_for()
    gpu.update(reset_failed=True)
    page.get_by_text("Automatic control could not be restored", exact=True).wait_for()
    page.get_by_text("camless could not restore automatic", exact=False).wait_for()
    gpu.update(retried=False, paused=False, reset_failed=False)
    page.get_by_text("Requested 55%", exact=True).wait_for()
    fixed = page.get_by_role("slider", name="Fixed speed")
    with page.expect_response("**/api/config"):
        fixed.press("Home")
    assert config["curve"][0]["duty"] == 0
    status["fans"][0]["duty"] = 0
    page.get_by_text("0% requested · GPU automatic", exact=True).wait_for()
    with page.expect_response("**/api/config"):
        fixed.press("ArrowRight")
    assert config["curve"][0]["duty"] == 30
    with page.expect_response("**/api/config"):
        page.get_by_role("radio", name="Silent", exact=True).click()
    assert config["curve"][0]["sensor"] == "gpu.temp"
    assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        for device in ["gpu", "gpu-amd-5-0-0"]:
            page = browser.new_page(device_scale_factor=1.5)
            check(page, device)
            page.close()
        browser.close()
