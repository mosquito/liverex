"""Walks through a session in the browser and takes the pictures of the manual."""

import os
import signal
import time
import zipfile
from pathlib import Path

from playwright.sync_api import sync_playwright

NAMES = {
    "XR18": [
        "Kick", "Snare", "Hi-hat", ("Toms",), ("OH",), "Bass", "Guitar", ("Lead", "Solo"),
        ("Keys",), "Vocal", ("Backing",), "Acoustic", "Audio", "Audio",
    ],
    "Zoom R16": [("Room",), "Talkback", "Mic", "DI", "Phone", "Audio", "Audio"],
}  # fmt: skip


def recorder():
    """The process that captures. The server starts it for each project."""
    for path in Path("/proc").glob("[0-9]*/cmdline"):
        try:
            args = path.read_bytes().split(b"\0")
        except OSError:
            continue
        if len(args) > 2 and args[1] in (b"new", b"resume") and args[2].startswith(b"/srv/recordings"):
            return int(path.parent.name)
    raise RuntimeError("no recorder is running")


def walk(url, out, only):
    out.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as p:
        browser = p.chromium.launch(executable_path=os.environ.get("CHROMIUM", "/usr/bin/chromium"))
        page = browser.new_page(viewport={"width": 1280, "height": 720}, device_scale_factor=1)
        errors = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(url)
        page.wait_for_selector("body.online")

        def shot(name):
            if not only or name in only:
                page.mouse.move(0, 0)
                page.wait_for_timeout(250)
                page.screenshot(path=out / f"{name}.png")
                print(name, flush=True)

        def rpc(method, **params):
            """A command that would take many clicks. It goes the same way as a click."""
            result = page.evaluate(
                """([method, params]) => new Promise((done, fail) => {
                  const s = new WebSocket(location.origin.replace('http', 'ws') + '/ws');
                  s.onopen = () => s.send(JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }));
                  s.onmessage = ({ data }) => {
                    if (typeof data !== 'string') return;
                    const m = JSON.parse(data);
                    if (m.id !== 1) return;
                    s.close();
                    m.error ? fail(new Error(method + ': ' + m.error.message)) : done(m.result);
                  };
                })""",
                [method, params],
            )
            page.wait_for_timeout(100)
            return result

        def view(name):
            page.click(f"nav button[value={name}]")
            page.wait_for_timeout(300)

        def hold(selector):
            page.hover(selector)
            page.mouse.down()
            page.wait_for_timeout(1000)
            page.mouse.up()
            page.wait_for_timeout(300)

        def close():
            page.click("#close")

        def record(seconds, marks=()):
            """One take, with markers at the given seconds."""
            start = time.monotonic()
            for at in marks:
                page.wait_for_timeout(max(0, (at - (time.monotonic() - start)) * 1000))
                page.click("#mark")
            page.wait_for_timeout(max(0, (seconds - (time.monotonic() - start)) * 1000))
            hold("#stop")

        shot("first-start")

        # Inputs, clock and MIDI.
        view("settings")
        page.click("#sources button:has-text('Zoom R16')")
        for port in page.query_selector_all("#ports button"):
            if port.inner_text().startswith(("Keyboard", "Drum pads")):
                port.click()
        page.evaluate("document.querySelector('#settingsView').scrollTop = 0")
        shot("settings")
        page.click("#saveSettings")
        page.wait_for_timeout(500)

        # Bluetooth and routes.
        def scroll(selector):
            page.evaluate("s => document.querySelector(s).scrollIntoView()", selector)

        def option(field, text):
            page.select_option(field, page.locator(f"{field} option", has_text=text).first.get_attribute("value"))

        view("settings")
        page.wait_for_selector("#phones button")
        scroll("#bluetooth")
        shot("bluetooth")
        option("#routeFrom", "Keyboard")
        option("#routeTo", "Synthesizer")
        page.click("#routes form button")
        for source in ("AirPlay", "Anna"):
            page.wait_for_timeout(500)
            page.select_option("#routeType", "audio")
            option("#routeFrom", source)
            option("#routeTo", "XR18 · 17–18")
            page.click("#routes form button")
        page.wait_for_timeout(1000)
        scroll("#routes")
        shot("routes")

        # Names and pairs, in the template editor.
        state = rpc("state.get")
        for bank in state["banks"]:
            index = bank["offset"]
            for name in NAMES[bank["name"]]:
                if pair := not isinstance(name, str) and len(name) == 1:
                    rpc("template.link", index=index, partner=index + 1, device=bank["id"])
                preset, custom = (name, "") if isinstance(name, str) else (name[0], name[-1] if len(name) > 1 else "")
                rpc(
                    "template.label", index=index, partner=index + 1 if pair else None, device=bank["id"],
                    preset=preset, suffix="$NUM", custom=custom,
                )  # fmt: skip
                index += 2 if pair else 1
        rpc("template.gates", devices=[b["id"] for b in state["banks"]], gate=-55)
        view("audio")
        shot("template")
        page.click("#strips .channel >> nth=0")
        shot("channel-name")
        close()
        page.click("#saveDraft")
        page.fill("#templateName", "Rehearsal room")
        page.check("#makeDefault")
        shot("template-save")
        page.click("#saveLayout button")
        page.wait_for_timeout(300)

        # The first project.
        rpc("tempo.set", click=True)
        view("projects")
        shot("ready")
        page.click("#newProject")
        page.wait_for_selector("#stop:not([disabled])")
        page.wait_for_timeout(4000)
        shot("recording")
        view("audio")
        page.wait_for_timeout(1500)
        shot("meters")
        page.click("#strips .gate >> nth=0")
        page.wait_for_timeout(700)
        shot("gate")
        close()
        page.select_option("#device", "Zoom R16")
        page.wait_for_timeout(1500)
        shot("second-interface")
        page.select_option("#device", "XR18")
        view("midi")
        for _ in range(40):
            if page.locator(".channels .active").count() >= 3:
                break
            page.wait_for_timeout(50)
        page.screenshot(path=out / "midi.png") if not only or "midi" in only else None
        page.click("#meterConfig")
        page.wait_for_timeout(500)
        shot("metronome")
        page.click("#cancelMetro")
        view("audio")
        record(16, (2, 9))
        page.wait_for_timeout(2500)
        shot("between-takes")
        page.click("#rec")
        record(14, (5,))
        page.click("#rec")
        page.wait_for_timeout(2500)
        hold("#lock")
        shot("stop-locked")
        hold("#lock")
        page.click("#expand")
        shot("session-log")
        close()
        page.click("#status")
        shot("status")
        close()
        record(8)
        view("projects")
        hold("#finish")
        page.wait_for_selector("#newProject:visible")

        # A project with a dropout: the recorder is frozen for longer than its buffer.
        page.click("#newProject")
        page.wait_for_selector("#stop:not([disabled])")
        page.wait_for_timeout(3000)
        pid = recorder()
        os.kill(pid, signal.SIGSTOP)
        time.sleep(3.2)
        os.kill(pid, signal.SIGCONT)
        page.wait_for_timeout(3000)
        page.click("#events")
        shot("status-dropout")
        close()
        record(1)
        hold("#finish")
        page.wait_for_selector("#newProject:visible")

        shot("projects")

        items = page.locator("#projectList button")
        items.nth(0).click()
        page.evaluate(
            "[...document.querySelectorAll('h3')].find(h => h.textContent.startsWith('Dropouts'))?.scrollIntoView()"
        )
        shot("dropouts")
        page.click("#backList")
        items.nth(1).click()
        shot("project")

        page.click("#exportProject")
        shot("export-rpp")
        page.click("#formatsOut button[value=STEMS]")
        page.uncheck("#raw")
        page.check("#metroStem")
        shot("export-stems")
        page.select_option("#codec", "Opus")
        shot("export-opus")
        page.click("#sendJob")
        page.wait_for_selector("#exportList > div:nth-of-type(1)", state="attached", timeout=30000)
        page.click("#exportProject")
        page.click("#formatsOut button[value=RPP]")
        page.click("#sendJob")
        page.wait_for_selector("#exportList > div:nth-of-type(2)", state="attached", timeout=30000)
        page.click("#backList")
        page.locator("#exportList").scroll_into_view_if_needed()
        shot("exports")
        with page.expect_download() as download:
            page.click("#exportList > div:has-text('RPP') a")
        with zipfile.ZipFile(download.value.path()) as archive:
            assert any(name.endswith("/session.rpp") for name in archive.namelist())
        # The next pictures show the page without exports.
        for left in (1, 0):
            hold("#exportList button")
            page.wait_for_function("n => document.querySelectorAll('#exportList > div').length === n", arg=left)
        items.nth(1).click()
        page.click("#exportProject")
        page.click("#formatsOut button[value=STEMS]")
        page.select_option("#codec", "WAV")
        close()
        page.click("#exportUsb")
        page.click("#formatsOut button[value=RPP]")
        page.click("#destination")
        page.wait_for_timeout(700)
        page.click("#entries button:has-text('Sessions')")
        page.wait_for_timeout(500)
        shot("usb")
        page.click("#selectDir")
        page.click("#sendJob")
        page.click("#backList")
        page.wait_for_selector("#ejectJob:visible", timeout=30000)
        shot("export-done")

        # A project whose recorder was killed.
        page.click("#newProject")
        page.wait_for_selector("#stop:not([disabled])")
        page.wait_for_timeout(6000)
        os.kill(recorder(), signal.SIGKILL)
        page.wait_for_selector("#newProject:visible", timeout=15000)
        page.wait_for_timeout(1000)
        items.nth(0).click()
        shot("incomplete")
        page.click("#recover")
        page.wait_for_timeout(2000)
        shot("recovered")
        if errors:
            raise SystemExit("\n".join(errors))
        browser.close()
