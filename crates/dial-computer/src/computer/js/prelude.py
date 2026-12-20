def _make_computer():
    import re

    def _encode_arg(value):
        if isinstance(value, re.Pattern):
            if not isinstance(value.pattern, str):
                raise TypeError("computer helpers require regular expressions with string patterns")
            flags = ""
            if value.flags & re.IGNORECASE:
                flags += "i"
            if value.flags & re.MULTILINE:
                flags += "m"
            if value.flags & re.DOTALL:
                flags += "s"
            return {"__dial_re": {"source": value.pattern, "flags": flags}}
        return value

    def _arguments(args, kwargs):
        values = list(args)
        while values and values[-1] is None:
            values.pop()
        values = [_encode_arg(value) for value in values]
        options = {
            key: _encode_arg(value)
            for key, value in kwargs.items()
            if value is not None
        }
        if options:
            values.append(options)
        return values

    async def _invoke(action, options):
        response = await __dial_prelude__(
            "computer",
            {
                **{
                    key: value
                    for key, value in options.items()
                    if value is not None
                },
                "action": action,
            },
        )
        if not isinstance(response, dict):
            raise RuntimeError("computer returned an invalid response")
        text = response.get("text")
        if isinstance(text, str) and text:
            print(text)
        # __dial_prelude__ returns raw ToolOutput.data, not a tool-result envelope.
        return response

    async def _call(chain):
        details = await _invoke("call", {"chain": chain})
        return details.get("value")

    def _step(method, args, kwargs):
        return {"method": method, "args": _arguments(args, kwargs)}

    class _Element:
        __slots__ = ("childCount", "description", "enabled", "focused", "selected", "nativeRole", "ref", "role", "title")

        def __init__(self, snapshot):
            for field in self.__slots__:
                setattr(self, field, snapshot.get(field))

        def __repr__(self):
            return f"<computer.Element ref={self.ref!r} role={self.role!r}>"

        async def _method(self, method, args, kwargs):
            return await _call([_step("ref", (self.ref,), {}), _step(method, args, kwargs)])

        async def value(self, *args, **kwargs):
            return await self._method("value", args, kwargs)

        async def setValue(self, *args, **kwargs):
            return await self._method("setValue", args, kwargs)

        async def bounds(self, *args, **kwargs):
            return await self._method("bounds", args, kwargs)

        async def attributes(self, *args, **kwargs):
            return await self._method("attributes", args, kwargs)

        async def actions(self, *args, **kwargs):
            return await self._method("actions", args, kwargs)

        async def activate(self, *args, **kwargs):
            return await self._method("activate", args, kwargs)

        async def perform(self, *args, **kwargs):
            return await self._method("perform", args, kwargs)

        async def press(self, *args, **kwargs):
            return await self._method("press", args, kwargs)

        async def click(self, *args, **kwargs):
            return await self._method("click", args, kwargs)

        async def focus(self, *args, **kwargs):
            return await self._method("focus", args, kwargs)

        async def parent(self):
            snapshot = await self._method("parent", (), {})
            return _Element(snapshot) if isinstance(snapshot, dict) else None

        async def children(self):
            return [_Element(snapshot) for snapshot in await self._method("children", (), {})]

    class _Namespace:
        __slots__ = ("_namespace", "_root")

        def __init__(self, root, namespace):
            self._root = root
            self._namespace = namespace

        async def _method(self, method, args, kwargs):
            return await self._root._method(f"{self._namespace}.{method}", args, kwargs)

    class _Menu(_Namespace):
        async def items(self, path=None):
            return await self._method("items", (path,), {})

        async def select(self, path):
            return await self._method("select", (path,), {})

    class _Act(_Namespace):
        async def press(self, options=None, **kwargs):
            return await self._method("press", (options,), kwargs)

        async def fill(self, options=None, **kwargs):
            return await self._method("fill", (options,), kwargs)

        async def background(self, steps):
            return await self._method("background", (steps,), {})

        async def saveExport(self, options=None, **kwargs):
            return await self._method("saveExport", (options,), kwargs)

    class _Task(_Namespace):
        async def start(self, task_id, goal):
            return await self._method("start", (task_id, goal), {})

        async def get(self, task_id):
            return await self._method("get", (task_id,), {})

        async def list(self):
            return await self._method("list", (), {})

        async def recordStep(self, task_id, step):
            return await self._method("recordStep", (task_id, step), {})

        async def block(self, options=None, **kwargs):
            return await self._method("block", (options,), kwargs)

        async def resume(self, task_id, answer):
            return await self._method("resume", (task_id, answer), {})

        async def complete(self, task_id, evidence=None):
            return await self._method("complete", (task_id, evidence), {})

    class _Apps(_Namespace):
        async def list(self, options=None, **kwargs):
            return await self._method("list", (options,), kwargs)

        async def open(self, id_or_name_or_path, options=None, **kwargs):
            return await self._method("open", (id_or_name_or_path, options), kwargs)

    class _Browser(_Namespace):
        async def capabilities(self):
            return await self._method("capabilities", (), {})

        async def tabs(self, options=None, **kwargs):
            if options is not None and kwargs:
                raise TypeError("pass browser.tabs options as a dictionary or keywords, not both")
            return await self._method("tabs", (options,), kwargs)

    class _Control(_Namespace):
        async def acquire(self, options=None, **kwargs):
            return await self._method("acquire", (options,), kwargs)

        async def release(self):
            return await self._method("release", (), {})

        async def state(self):
            return await self._method("state", (), {})

    class _InputTarget:
        __slots__ = ()

        async def screenshot(self, *args, **kwargs):
            return await self._method("screenshot", args, kwargs)

        capture = screenshot

        async def zoom(self, region, *args, **kwargs):
            return await self._method("zoom", (region, *args), kwargs)

        async def locate(self, description):
            return await self._method("locate", (description,), {})

        async def click(self, *args, **kwargs):
            return await self._method("click", args, kwargs)

        async def doubleClick(self, *args, **kwargs):
            return await self._method("doubleClick", args, kwargs)

        async def move(self, *args, **kwargs):
            return await self._method("move", args, kwargs)

        async def drag(self, *args, **kwargs):
            return await self._method("drag", args, kwargs)

        async def scroll(self, *args, **kwargs):
            return await self._method("scroll", args, kwargs)

        async def type(self, *args, **kwargs):
            return await self._method("type", args, kwargs)

        async def press(self, *args, **kwargs):
            return await self._method("press", args, kwargs)

        async def holdKeys(self, keys, options=None, **kwargs):
            return await self._method("holdKeys", (keys, options), kwargs)

        async def holdMouse(self, x, y=None, options=None, **kwargs):
            if isinstance(x, dict) and y is None:
                return await self._method("holdMouse", (x, options), kwargs)
            return await self._method("holdMouse", (x, y, options), kwargs)

    class _Display(_InputTarget):
        __slots__ = ("id",)

        def __init__(self, snapshot):
            self.id = snapshot["id"]

        async def _method(self, method, args, kwargs):
            return await _call([_step("display", (self.id,), {}), _step(method, args, kwargs)])

    class _Window(_InputTarget):
        __slots__ = ("act", "app", "binding", "bounds", "focused", "id", "menu", "pid", "title")

        def __init__(self, snapshot):
            for field in ("id", "binding", "app", "title", "pid", "bounds", "focused"):
                setattr(self, field, snapshot.get(field))
            self.menu = _Menu(self, "menu")
            self.act = _Act(self, "act")

        async def observe(self, options=None, **kwargs):
            return await self._method("observe", (options,), kwargs)

        async def bringToCurrentSpace(self):
            return await self._method("bringToCurrentSpace", (), {})

        def __repr__(self):
            return f"<computer.Window id={self.id!r} app={self.app!r}>"

        async def _method(self, method, args, kwargs):
            selector = {"binding": self.binding} if self.binding else self.id
            return await _call([_step("window", (selector,), {}), _step(method, args, kwargs)])

        async def raise_(self, *args, **kwargs):
            return await self._method("raise", args, kwargs)

        async def ax(self, *args, **kwargs):
            return await self._method("ax", args, kwargs)

        async def axQuery(self, *args, **kwargs):
            return await self._method("axQuery", args, kwargs)

        async def find(self, *args, **kwargs):
            return [_Element(snapshot) for snapshot in await self._method("find", args, kwargs)]

        async def ref(self, ref):
            """Resolve a live accessibility element by its `[ref=eN]` tag."""
            snapshot = await _call([_step("ref", (ref,), {})])
            return _Element(snapshot) if isinstance(snapshot, dict) else None

    class _ListedWindow(dict):
        """Keep existing mapping access while routing helpers through the original window ID."""
        def __init__(self, snapshot):
            super().__init__(snapshot)
            self._window = _Window(snapshot)

        def __getattr__(self, name):
            return getattr(self._window, name)

    class _Clipboard:
        __slots__ = ()

        async def read(self):
            return await _call([_step("clipboard.read", (), {})])

        async def write(self, text):
            return await _call([_step("clipboard.write", (text,), {})])

    class _Computer(_InputTarget):
        __slots__ = ("apps", "browser", "clipboard", "control", "task")

        def __init__(self):
            self.clipboard = _Clipboard()
            self.apps = _Apps(self, "apps")
            self.browser = _Browser(self, "browser")
            self.control = _Control(self, "control")
            self.task = _Task(self, "task")

        async def help(self, topic=None):
            return await self._method("help", (topic,), {})

        async def display(self, selector):
            return _Display(await self._method("display", (selector,), {}))

        def __repr__(self):
            return "<computer>"

        async def _method(self, method, args, kwargs):
            return await _call([_step(method, args, kwargs)])

        async def displays(self, *args, **kwargs):
            return await self._method("displays", args, kwargs)

        async def windows(self, *args, **kwargs):
            return [_ListedWindow(w) for w in await self._method("windows", args, kwargs)]

        async def window(self, *args, **kwargs):
            """Resolve one window by ID, binding, or app/title/pid/focused filters."""
            # _arguments omits None keywords; never drop the identity guard.
            if "binding" in kwargs and kwargs["binding"] is None:
                raise ValueError("Window binding unavailable; refresh windows() and verify the intended window.")
            snapshot = await self._method("window", args, kwargs)
            return _Window(snapshot) if isinstance(snapshot, dict) else None

        async def focusedWindow(self):
            snapshot = await self._method("focusedWindow", (), {})
            return _Window(snapshot) if isinstance(snapshot, dict) else None

        async def elementAt(self, x, y=None):
            snapshot = await self._method("elementAt", (x, y), {})
            return _Element(snapshot) if isinstance(snapshot, dict) else None

        async def focusedElement(self):
            snapshot = await self._method("focusedElement", (), {})
            return _Element(snapshot) if isinstance(snapshot, dict) else None

        async def ref(self, ref):
            """Resolve a live accessibility element by its `[ref=eN]` tag."""
            snapshot = await self._method("ref", (ref,), {})
            return _Element(snapshot) if isinstance(snapshot, dict) else None

        async def run(self, code, *, read_only=None, timeout=None):
            """Run a JavaScript code string in the persistent desktop session and return its value."""
            if not isinstance(code, str):
                raise TypeError("computer.run() expects a JavaScript code string")
            details = await _invoke(
                "run",
                {"code": code, "read_only": read_only, "timeout": timeout},
            )
            return details.get("value")

        async def capabilities(self):
            """Return native backend capabilities and permission state, or None when unavailable."""
            details = await _invoke("capabilities", {})
            return details if "backend" in details else None

        async def close(self):
            """End the persistent desktop session; later calls fail."""
            await _invoke("close", {})

    return _Computer()


computer = _make_computer()
del _make_computer
