"""Who speaks with the servers of a twin's world: a phone or a page (``backend/contracts/play``'s ``Link``), the microphone of a
phone, and the tap between the gateway and the stage. Everything that comes is written down as it comes."""

import asyncio
import hashlib
import json
import runpy
from collections import deque
from pathlib import Path

import websockets
from haru_realtime import FRAME_SECONDS

PLAY = runpy.run_path(str(Path(__file__).resolve().parents[3] / "backend/contracts/play/__main__.py"), run_name="play")
matches = PLAY["matches"]
fill = PLAY["fill"]  # "${name}" in a message to send: a value a ``wait`` has saved


class Peer(PLAY["Link"]):
    """A link that keeps everything, the sound too: ("message", value), ("invalid", text), ("sound", bytes), ("closed", code)."""

    def __init__(self, name: str, spec: dict, address: str, token: str):
        super().__init__(name, {"may": [], **spec}, address, token)
        self.log: list[tuple] = []
        self.cursor = 0  # what a ``wait`` has seen already
        self.mic: asyncio.Task | None = None
        self.queued: deque[bytes] = deque()  # guard: no-bound: the frames of one step of a scene

    async def read(self, ws, queue):
        try:
            async for raw in ws:
                await self.flowing.wait()
                if isinstance(raw, bytes) and self.end == "receiver":
                    frame = {"kind": raw[0] if raw else 0, "at": int.from_bytes(raw[1:9], "big"), "size": len(raw) - 9, "body": raw[9:73].hex(), "sha256": hashlib.sha256(raw).hexdigest()}
                    if why := self.frames["whole"](raw):
                        frame["invalid"] = why
                    self.log.append(("message", frame))
                    continue
                if isinstance(raw, bytes):
                    self.log.append(("sound", raw))
                    continue
                try:
                    message = json.loads(raw)
                except ValueError:
                    self.log.append(("invalid", raw[:400]))
                    continue
                wrong = next(iter(self.back.iter_errors(message)), None)
                self.log.append(("invalid" if wrong else "message", message))
        except websockets.ConnectionClosed:
            pass
        self.log.append(("closed", ws.close_code))

    def listen(self, on: bool) -> None:
        """The microphone: a frame each ``FRAME_SECONDS``, silence while nobody speaks, as the app sends them."""
        if on and self.mic is None:
            self.mic = asyncio.create_task(self._frames(self.ws))
        elif not on and self.mic is not None:
            self.mic.cancel()
            self.mic = None

    async def _frames(self, ws):
        silence = bytes(6400)
        loop = asyncio.get_running_loop()
        at = loop.time()
        while True:
            try:
                await ws.send(self.queued.popleft() if self.queued else silence)
            except websockets.ConnectionClosed:
                self.queued.clear()
                return
            at += FRAME_SECONDS
            await asyncio.sleep(max(0.0, at - loop.time()))


class Tap:
    """The gateway's line to the stage, as the gateway is told it is (``VELODY_STAGE_WS``). With a stage behind it, everything is
    passed on; without one, the tap is the stage and a scene speaks for it (``{"send": ..., "on": "stage"}``)."""

    def __init__(self, port: int, behind: int | None):
        self.port, self.behind = port, behind
        self.log: list[tuple] = []
        self.cursor = 0
        self.gateway = None
        self.server = None

    async def start(self) -> None:
        self.server = await websockets.serve(self._line, "127.0.0.1", self.port, max_size=2**24, process_request=self._away)

    async def stop(self) -> None:
        if self.server is not None:
            self.server.close()
            await self.server.wait_closed()

    async def _away(self, connection, request):
        """While the stage is stopped, the gateway is refused at its opening, as by a port nobody listens on."""
        if self.behind is not None:
            try:
                (await asyncio.open_connection("127.0.0.1", self.behind))[1].close()
            except OSError:
                return connection.respond(503, "the stage is away\n")
        return None

    def _note(self, way: str, raw) -> None:
        try:
            self.log.append((way, json.loads(raw)))
        except ValueError:
            self.log.append((way, raw if isinstance(raw, str) else {"bytes": len(raw)}))

    async def _line(self, ws):
        """One line of the gateway, passed on to the stage when there is one."""
        try:
            if self.behind is None:
                self._opened(ws)
                async for raw in ws:
                    self._note("to_stage", raw)
            else:
                async with websockets.connect(f"ws://127.0.0.1:{self.behind}{ws.request.path}", max_size=2**24, proxy=None) as stage:
                    self._opened(ws)
                    ways = [asyncio.create_task(self._pass(ws, stage, "to_stage")), asyncio.create_task(self._pass(stage, ws, "from_stage"))]
                    _, unfinished = await asyncio.wait(ways, return_when=asyncio.FIRST_COMPLETED)
                    for way in unfinished:
                        way.cancel()
        except websockets.ConnectionClosed, OSError:
            pass
        if self.gateway is ws:
            self.gateway = None
            self.log.append(("closed", None))

    def _opened(self, ws) -> None:
        self.log.append(("opened", ws.request.path))
        self.gateway = ws

    async def _pass(self, source, sink, way: str) -> None:
        async for raw in source:
            self._note(way, raw)
            await sink.send(raw)

    async def send(self, message: dict) -> None:
        if self.gateway is None:
            raise ValueError("the gateway has no line to the stage")
        self._note("from_stage", json.dumps(message, ensure_ascii=False))
        await self.gateway.send(json.dumps(message, ensure_ascii=False))
