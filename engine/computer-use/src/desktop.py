"""One JSON request per process. The Rust host owns approvals, timeouts and cancellation."""
import base64
import contextlib
import hashlib
import io
import json
import os
import sys

MAC = sys.platform == "darwin"
LIMIT = 700


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def ident(*values):
    return hashlib.sha256(json.dumps(values).encode()).hexdigest()[:15]


def rect(x, y, w, h):
    return dict(x=int(x), y=int(y), width=int(w), height=int(h))


def info(w):
    app, pid = str(w.getAppName()), int(w.getPID())
    title = str(w.title)
    handle = str(int(ident(pid, str(w.getHandle()), title if MAC else ""), 16))
    return dict(handle=handle, pid=pid, app=app, title=title, focused=bool(w.isActive),
                minimized=bool(w.isMinimized), allowed=False, bounds=rect(*w.box))


def windows():
    import pywinctl
    result = {}
    for w in pywinctl.getAllWindows():
        try:
            data = info(w)
        except Exception:
            continue  # a window can disappear between enumeration and inspection
        key = data["handle"]
        result[key] = None if key in result else (w, data)
    return [pair for pair in result.values() if pair]


def resolve(handle):
    matches = [pair for pair in windows() if pair[1]["handle"] == str(handle)]
    require(len(matches) == 1, "Window is missing or ambiguous. Refresh the window list.")
    check_prompt(matches[0][1])
    return matches[0]


def check_prompt(data):
    name = data["app"].lower()
    require(not any(s in name for s in ("loginwindow", "securityagent", "coreauth",
                "polkit", "pinentry", "keyring", "screensaver", "kscreenlocker", "authdialog")),
            "security prompt")


def foreground():
    import pywinctl
    w = pywinctl.getActiveWindow()
    require(w, "No focused window")
    data = info(w)
    check_prompt(data)
    return data


def attr(el, key):
    import ApplicationServices as ax
    err, value = ax.AXUIElementCopyAttributeValue(el, "AX" + key, None)
    return value if not err else None


def accessible(data):
    if MAC:
        import ApplicationServices as ax
        app = ax.AXUIElementCreateApplication(data["pid"])
        roots = list(attr(app, "Windows") or [])
        title = lambda el: str(attr(el, "Title") or "")
    else:
        import pyatspi
        roots = [r for app in pyatspi.Registry.getDesktop(0)
                 if app and app.get_process_id() == data["pid"] for r in app if r]
        title = lambda el: str(el.name or "")
    matches = [r for r in roots if title(r) == data["title"]]
    require(len(matches) == 1, "No unique accessibility window. Check accessibility permissions.")
    return matches[0]


def describe(el, depth, element_path, w):
    bounds = rect(0, 0, 0, 0)
    if MAC:
        import ApplicationServices as ax
        role = str(attr(el, "Role") or "AXUnknown")
        private = "secure" in str(attr(el, "Subrole")).lower() or "password" in role.lower()
        name = attr(el, "Title") or attr(el, "Description") or ""
        focused, enabled = bool(attr(el, "Focused")), attr(el, "Enabled") is not False
        value = None if private else attr(el, "Value")
        pos, size = attr(el, "Position"), attr(el, "Size")
        if pos and size:
            ok1, p = ax.AXValueGetValue(pos, ax.kAXValueCGPointType, None)
            ok2, s = ax.AXValueGetValue(size, ax.kAXValueCGSizeType, None)
            if ok1 and ok2:
                bounds = rect(p.x, p.y, s.width, s.height)
    else:
        import pyatspi as at
        state = el.getState()
        role = str(el.getRoleName())
        private = "password" in role.lower() or "protected" in role.lower()
        name, value = el.name or "", None
        focused, enabled = state.contains(at.STATE_FOCUSED), state.contains(at.STATE_ENABLED)
        if "Component" in el.get_interfaces():
            b = el.queryComponent().getExtents(at.DESKTOP_COORDS)
            bounds = rect(b.x, b.y, b.width, b.height)
    name = "" if private else str(name)[:500]
    return dict(id="e" + ident(w["handle"], element_path, role, name, bounds),
                role=role, name=name, depth=depth, bounds=bounds, focused=bool(focused),
                enabled=bool(enabled), isPassword=private, offscreen=bounds["width"] <= 0,
                value=str(value)[:500] if isinstance(value, (str, int, float)) else None,
                patterns=[] if private else ["focus"])


def walk(w, depth):
    stack = [(accessible(w), [])]
    while stack:
        el, path = stack.pop()
        node = describe(el, len(path), path, w)
        yield el, node
        if len(path) < depth and not node["isPassword"]:
            children = (attr(el, "Children") or []) if MAC else el
            for idx in reversed(range(min(len(children), LIMIT + 1))):
                child = children[idx]
                if child:
                    stack.append((child, path + [idx]))


def verify_input(w):
    require(foreground()["handle"] == w["handle"], "Focus changed. Retry the action.")
    if MAC:
        import ApplicationServices as ax
        active = attr(ax.AXUIElementCreateApplication(w["pid"]), "FocusedUIElement")
        require(active and attr(active, "Role"), "Cannot verify the focused control")
        require("secure" not in str(attr(active, "Subrole")).lower(), "password")
    else:
        for i, (_, n) in enumerate(walk(w, 32)):
            if n["focused"] and n["depth"] > 0:
                require(not n["isPassword"], "password")
                return
            if i >= LIMIT:
                break
        raise RuntimeError("Cannot verify the focused control")


def perform(el, node, action):
    require(not node["isPassword"], "password")
    require(node["enabled"], "Control is disabled")
    if MAC:
        import ApplicationServices as ax
        if isinstance(action, dict):
            key, value = "AXValue", action["SetValue"]
        elif action in ("Invoke", "Toggle", "ScrollIntoView"):
            api = "AXScrollToVisible" if action == "ScrollIntoView" else "AXPress"
            return ax.AXUIElementPerformAction(el, api) == 0
        else:
            key, value = {"Focus": ("AXFocused", True), "Select": ("AXSelected", True),
                          "Expand": ("AXExpanded", True), "Collapse": ("AXExpanded", False)}[action]
        return ax.AXUIElementSetAttributeValue(el, key, value) == 0
    if isinstance(action, dict):
        return el.queryEditableText().setTextContents(action["SetValue"])
    if action == "Focus":
        return el.queryComponent().grabFocus()
    if action == "Select":
        return el.parent.querySelection().selectChild(el.getIndexInParent())
    if action == "ScrollIntoView":
        import pyatspi
        return el.queryComponent().scrollTo(pyatspi.SCROLL_ANYWHERE)
    choices = {"Invoke": ("click", "press", "activate", "open"), "Toggle": ("toggle", "click"),
               "Expand": ("expand",), "Collapse": ("collapse",)}[action]
    actions = el.queryAction()
    return any(actions.doAction(i) for i in range(actions.nActions)
               if actions.getName(i).lower() in choices)


def capture(target, maximum):
    import mss
    from PIL import Image, ImageGrab
    w = None
    if isinstance(target, dict) and "Window" in target:
        native, w = resolve(target["Window"])
        require(not w["minimized"], "Restore the window to capture it")
        area = w["bounds"]
        # Never silently substitute a full-screen crop for a single application.
        if MAC:
            import Quartz as q
            items = q.CGWindowListCopyWindowInfo(q.kCGWindowListOptionOnScreenOnly, 0)
            ids = [it["kCGWindowNumber"] for it in items if it["kCGWindowOwnerPID"] == w["pid"]
                   and it.get("kCGWindowName", "") == w["title"] and it["kCGWindowLayer"] == 0]
            require(len(ids) == 1, "Window capture requires a unique visible window")
            image = ImageGrab.grab(window=int(ids[0]))
        else:
            from Xlib import X, display
            d = display.Display()
            window = d.create_resource_object("window", int(native.getHandle()))
            geom = window.get_geometry()
            area = rect(area["x"], area["y"], geom.width, geom.height)
            raw = window.get_image(0, 0, geom.width, geom.height, X.ZPixmap, 0xffffffff)
            image = Image.frombytes("RGB", (geom.width, geom.height), raw.data, "raw", "BGRX")
    else:
        with mss.mss() as screen:
            if target == "Screen":
                box = screen.monitors[0]
            elif "Monitor" in target:
                box = screen.monitors[1 + target["Monitor"]]
            else:
                r = target["Region"]
                box = dict(left=int(r["x"]), top=int(r["y"]), width=int(r["width"]), height=int(r["height"]))
            area = monitor_rect(box)
            raw = screen.grab(box)
            image = Image.frombytes("RGB", raw.size, raw.rgb)
    if maximum:
        image.thumbnail((maximum, maximum))
    out = io.BytesIO()
    image.save(out, format="PNG")
    return dict(width=image.width, height=image.height, data=base64.b64encode(out.getvalue()).decode(),
                rect=area, window=w)


def monitor_rect(m):
    return rect(m["left"], m["top"], m["width"], m["height"])


def keyboard(op, args):
    import pyautogui as gui
    w = foreground()
    if op == "type":
        require(args.isascii(), "Use the accessibility SetValue action for Unicode text")
        import re
        for chunk in re.split(r"([\t\n])", args.replace("\r\n", "\n")):
            if chunk:
                verify_input(w)
                if chunk in ("\t", "\n"):
                    gui.press("tab" if chunk == "\t" else "enter")
                else:
                    gui.write(chunk, interval=0.012)
    else:
        for combo in args:
            verify_input(w)
            keys = combo.split("+")
            if combo.endswith("+"):
                keys = keys[:-2] + ["+"]
            aliases = {"cmd": "command" if MAC else "ctrl", "win": "command" if MAC else "win"}
            keys = [aliases.get(k, k) for k in keys]
            require(all(gui.isValidKey(k) for k in keys), "Unknown keyboard key")
            gui.hotkey(*keys)


def mouse(args):
    import pyautogui as gui
    x, y, action = args
    if action == "Move":
        gui.moveTo(x, y)
    elif "Click" in action:
        opts = action["Click"]
        gui.click(x, y, clicks=2 if opts["double"] else 1, button=opts["button"].lower())
    elif "Drag" in action:
        gui.moveTo(x, y)
        gui.dragTo(action["Drag"]["to_x"], action["Drag"]["to_y"], duration=0.3)
    else:
        dx, dy = action["Scroll"]["dx"], action["Scroll"]["dy"]
        require(abs(dx) + abs(dy) <= 100, "Scroll request too large")
        if dx:
            gui.hscroll(dx, x, y)
        if dy:
            gui.scroll(-dy, x, y)


def run(op, args):
    require(MAC or (sys.platform.startswith("linux") and os.getenv("DISPLAY")
                    and not os.getenv("WAYLAND_DISPLAY") and os.getenv("XDG_SESSION_TYPE") != "wayland"),
            "Use an X11 desktop or macOS with Accessibility and Screen Recording")
    if MAC:
        import ApplicationServices as ax
        import Quartz
        require(ax.AXIsProcessTrusted() and Quartz.CGPreflightScreenCaptureAccess(),
                "Allow Accessibility and Screen Recording for this desktop session")
    else:
        import pyatspi
    import pywinctl
    if op == "check":
        import PIL.ImageGrab, mss, pyautogui, pyperclip
        return
    if op == "list":
        return [w for _, w in windows()]
    if op == "at":
        w = pywinctl.getTopWindowAt(*args)
        return info(w) if w else None
    if op == "monitors":
        import mss
        with mss.mss() as screen:
            return [dict(index=i, primary=i == 0, bounds=monitor_rect(m), workArea=monitor_rect(m), scale=1)
                    for i, m in enumerate(screen.monitors[1:])]
    foreground()
    if op == "secure":
        return
    if op == "capture":
        return capture(*args)
    if op == "window":
        w, _ = resolve(args[0])
        action = args[1]
        if isinstance(action, dict):
            if "Move" in action:
                result = w.moveTo(action["Move"]["x"], action["Move"]["y"])
            else:
                result = w.resizeTo(action["Resize"]["width"], action["Resize"]["height"])
        else:
            result = {"Focus": w.activate, "Close": w.close, "Restore": w.restore,
                      "Minimize": w.minimize, "Maximize": w.maximize}[action]()
        require(result is not False, "Window action failed")
        return
    if op in ("action", "tree"):
        _, w = resolve(args[0])
        nodes = []
        for el, node in walk(w, args[1] if op == "tree" else 32):
            if len(nodes) == LIMIT:
                break
            if op == "action" and node["id"] == args[1]:
                require(perform(el, node, args[2]), "Accessibility action unavailable")
                return "Done"
            nodes.append(node)
        require(op == "tree", "Control changed. Refresh the accessibility tree.")
        return [w, nodes, len(nodes) == LIMIT]
    if op == "mouse":
        return mouse(args)
    if op in ("type", "keys"):
        return keyboard(op, args)
    import pyperclip
    if op == "clipboardGet":
        return pyperclip.paste()
    require(op == "clipboardSet", "Unsupported desktop operation")
    pyperclip.copy(args)


if __name__ == "__main__":
    try:
        with contextlib.redirect_stdout(sys.stderr):
            result = run(*json.load(sys.stdin))
        print(json.dumps({"result": result}))
    except Exception as e:
        # Never echo request data, clipboard contents or typed text in errors.
        print(json.dumps({"error": str(e) if type(e) in (ModuleNotFoundError, RuntimeError)
                          else type(e).__name__ + " in desktop adapter"}))
