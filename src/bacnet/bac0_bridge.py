"""BAC0 bridge for ANYSUPPLY Tool.

Usage: bac0_bridge.py <ip>/<prefix> <port>

Reads one JSON request per line on stdin and writes one JSON reply per line on stdout.
Property values are returned as the raw BACnet encoding (hex), so the application shows
them exactly like the values read by its built-in engine.
"""
import asyncio
import json
import os
import socket
import sys
import threading

# Libraries may print; keep the real stdout for replies only.
OUT = os.fdopen(os.dup(sys.stdout.fileno()), "w", encoding="utf-8")
sys.stdout = sys.stderr


def reply(**kw):
    OUT.write(json.dumps(kw) + "\n")
    OUT.flush()


def error(e):
    """BACnet error / reject / abort as a dict."""
    from bacpypes3.apdu import AbortPDU, ErrorPDU, RejectPDU

    if isinstance(e, ErrorPDU):
        e = getattr(e, "errorType", None) or e
        return {"class": int(e.errorClass), "code": int(e.errorCode)}
    if isinstance(e, RejectPDU):
        return {"reject": int(e.apduAbortRejectReason)}
    if isinstance(e, AbortPDU):
        if str(e.apduAbortRejectReason) in ("tsm-timeout", "no-response"):
            return {"timeout": True}
        return {"abort": int(e.apduAbortRejectReason)}
    return {"message": f"{type(e).__name__}: {e}"}


def raw(value):
    """Hex of a property value as received, including its opening and closing tag."""
    return bytes(value.tagList.encode().pduData).hex()


class Bridge:
    def __init__(self, network):
        self.network = network
        self.app = network.this_application.app

    async def request(self, req):
        from bacpypes3.apdu import ErrorRejectAbortNack

        try:
            res = await self.app.request(req)
        except ErrorRejectAbortNack as e:
            res = e
        if res is None:
            raise RuntimeError("no reply")
        if isinstance(res, ErrorRejectAbortNack):
            raise res
        return res

    async def collect(self, low, high, addresses, wait):
        """Sends a Who-Is to every address and returns the I-Am messages of the next `wait` seconds.

        Application.who_is() drops the replies to a broadcast on another subnet, because it takes
        that address for a single device. Here every reply counts, whatever its source.
        """
        from bacpypes3.apdu import WhoIsRequest
        from bacpypes3.service.device import WhoIsFuture

        if not hasattr(self.app, "_who_is_futures"):
            self.app._who_is_futures = []
        replies = WhoIsFuture(self.app, None, low, high, wait)
        self.app._who_is_futures.append(replies)
        for address in addresses:
            req = WhoIsRequest(destination=address)
            if low is not None:
                req.deviceInstanceRangeLowLimit = low
                req.deviceInstanceRangeHighLimit = high
            self.app.request(req)
        return await replies.future

    async def who_is(self, m):
        from bacpypes3.pdu import Address, LocalBroadcast

        low, high = m.get("range") or (None, None)
        wait = m["wait"]
        found = {}

        def add(i_am):
            a = i_am.pduSource
            route = a.addrRoute
            found.setdefault(int(i_am.iAmDeviceIdentifier[1]), {
                "address": str(route if route is not None else a),
                "net": None if a.addrNet is None else [a.addrNet, bytes(a.addrAddr).hex()],
                "max_apdu": int(i_am.maxAPDULengthAccepted),
                "segmentation": int(i_am.segmentationSupported),
                "vendor": int(i_am.vendorID),
            })

        dest = m.get("dest")
        for i_am in await self.collect(low, high, [Address(dest) if dest else LocalBroadcast()], wait):
            add(i_am)
        if not dest:
            # BAC0 also asks the routers for the networks behind them: search those, all at once.
            routers = await self.network.whois_router_to_network() or []
            numbers = sorted({n for _, message in routers for n in message.iartnNetworkList})
            if numbers:
                for i_am in await self.collect(low, high, [Address(f"{n}:*") for n in numbers], wait):
                    add(i_am)
        return {"devices": [dict(instance=k, **v) for k, v in sorted(found.items())]}

    def target(self, m):
        from bacpypes3.pdu import Address

        net = m.get("net")
        return Address(f"{net[0]}:0x{net[1]}@{m['address']}" if net else m["address"])

    def set_timing(self, m):
        device = self.app.device_object
        device.apduTimeout = m["timeout"]
        device.numberOfApduRetries = m["retries"]

    async def read(self, m):
        from bacpypes3.apdu import ReadPropertyRequest

        self.set_timing(m)
        req = ReadPropertyRequest(objectIdentifier=tuple(m["object"]), propertyIdentifier=m["prop"], destination=self.target(m))
        if m.get("index") is not None:
            req.propertyArrayIndex = m["index"]
        return {"value": raw((await self.request(req)).propertyValue)}

    async def write(self, m):
        from bacpypes3.apdu import WritePropertyRequest
        from bacpypes3.constructeddata import Any
        from bacpypes3.pdu import PDUData
        from bacpypes3.primitivedata import TagList

        self.set_timing(m)
        await self.request(WritePropertyRequest(
            objectIdentifier=tuple(m["object"]),
            propertyIdentifier=m["prop"],
            propertyValue=Any(TagList.decode(PDUData(bytes.fromhex(m["value"])))),
            priority=m["priority"],
            destination=self.target(m),
        ))
        return {"written": True}

    async def read_multiple(self, m):
        from bacpypes3.apdu import ReadPropertyMultipleRequest
        from bacpypes3.basetypes import PropertyReference, ReadAccessSpecification

        self.set_timing(m)
        spec = ReadAccessSpecification(
            objectIdentifier=tuple(m["object"]),
            listOfPropertyReferences=[PropertyReference(propertyIdentifier=p) for p in m["props"]],
        )
        ack = await self.request(ReadPropertyMultipleRequest(listOfReadAccessSpecifications=[spec], destination=self.target(m)))
        results = []
        for access in ack.listOfReadAccessResults:
            for item in access.listOfResults:
                one = {"prop": int(item.propertyIdentifier)}
                if item.readResult.propertyValue is not None:
                    one["value"] = raw(item.readResult.propertyValue)
                else:
                    e = item.readResult.propertyAccessError
                    one["error"] = {"class": int(e.errorClass), "code": int(e.errorCode)}
                results.append(one)
        return {"results": results}


async def main():
    ip, port = sys.argv[1], int(sys.argv[2])
    # bacpypes3 keeps retrying forever when the port is taken: check it first.
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind((ip.split("/")[0], port))

    loop = asyncio.get_running_loop()
    lines = asyncio.Queue()

    def read_stdin():
        for line in sys.stdin:
            loop.call_soon_threadsafe(lines.put_nowait, line)
        # The application is gone: free the UDP port now, even in the middle of a request.
        os._exit(0)

    threading.Thread(target=read_stdin, daemon=True).start()

    import BAC0
    from bacpypes3.settings import settings

    BAC0.log_level("silence")
    settings.route_aware = True  # keep the router address of devices behind a router
    bridge = Bridge(BAC0.lite(ip=f"{ip}:{port}", ping=False))
    reply(ready=True, version=BAC0.version)

    calls = {"who_is": bridge.who_is, "read": bridge.read, "write": bridge.write, "read_multiple": bridge.read_multiple}
    while True:
        line = await lines.get()
        try:
            m = json.loads(line)
            reply(**await calls[m["op"]](m))
        except BaseException as e:  # bacpypes3 errors derive from BaseException
            reply(error=error(e))


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except Exception as e:
        reply(error={"message": f"{type(e).__name__}: {e}"})
    finally:
        OUT.flush()
        os._exit(0)
