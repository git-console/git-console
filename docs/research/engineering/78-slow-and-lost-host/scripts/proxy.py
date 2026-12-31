"""An HTTPS tunnel (CONNECT) that can be slow, silent or gone.

usage: proxy.py <port> <mode file> <log file>

gic takes it from HTTPS_PROXY, so the release binary meets the fault with
its real retries, timeouts and pacing. The tunnel carries TLS bytes only: it
cannot read a request or an answer. The mode file holds one word, read
every 50 ms:

  pass         forwards at once
  delay:<ms>   each piece of an answer comes <ms> later
  hang         accepts and forwards nothing, open tunnels too (lost Wi-Fi)
  cut          closes open tunnels and refuses new ones (cable out)
  dead         open tunnels stay silent for ever, new ones work (a laptop
               that woke up, or changed its Wi-Fi)

The log has one line per tunnel: time, `open` or `refused`, the mode.
"""
import asyncio, sys, time

port, mode_file, log_file = int(sys.argv[1]), sys.argv[2], sys.argv[3]
mode = "pass"
tunnels = set()
dead = set()


def log(what):
    with open(log_file, "a") as f:
        f.write(f"{time.time():.3f} {what} {mode}\n")


async def follow_mode():
    global mode
    while True:
        try:
            new = open(mode_file).read().strip() or mode
        except FileNotFoundError:
            new = mode
        if new != mode:
            mode = new
            log("mode")
            if mode == "cut":
                for w in list(tunnels):
                    w.transport.abort()
            if mode == "dead":
                dead.update(tunnels)
        await asyncio.sleep(0.05)


async def held(w):
    while mode == "hang" or w in dead:
        await asyncio.sleep(0.05)


async def up(r, w):
    """gic to the host."""
    while data := await r.read(65536):
        await held(w)
        w.write(data)
        await w.drain()


async def down(r, w):
    """The host to gic, each piece late by the delay of its arrival. Pieces
    keep their order, and a delay does not add up over the pieces."""
    line = asyncio.Queue(64)

    async def send():
        while (item := await line.get()) is not None:
            due, data = item
            await asyncio.sleep(max(0, due - time.monotonic()))
            await held(w)
            w.write(data)
            await w.drain()
    sender = asyncio.create_task(send())
    while data := await r.read(65536):
        late = int(mode.split(":")[1]) / 1000 if mode.startswith("delay:") else 0
        await line.put((time.monotonic() + late, data))
    await line.put(None)
    await sender


async def serve(r, w):
    host = None
    try:
        head = await r.readuntil(b"\r\n\r\n")
        target = head.split()[1].decode()
        if mode == "cut":
            log("refused")
            w.transport.abort()
            return
        log("open")
        tunnels.add(w)
        await held(w)
        name, p = target.rsplit(":", 1)
        hr, host = await asyncio.open_connection(name, int(p))
        tunnels.add(host)
        w.write(b"HTTP/1.1 200 OK\r\n\r\n")
        ways = [asyncio.create_task(up(r, host)), asyncio.create_task(down(hr, w))]
        await asyncio.wait(ways, return_when=asyncio.FIRST_COMPLETED)
        for t in ways:
            t.cancel()
    except (OSError, asyncio.IncompleteReadError):
        pass
    finally:
        for x in (w, host):
            if x:
                tunnels.discard(x)
                dead.discard(x)
                x.close()


async def main():
    server = await asyncio.start_server(serve, "127.0.0.1", port)
    asyncio.create_task(follow_mode())
    async with server:
        await server.serve_forever()

asyncio.run(main())
