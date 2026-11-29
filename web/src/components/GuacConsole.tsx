import { useEffect, useRef, useState } from "react";
import Guacamole from "../vendor/guacamole-common";
import { api, wsUrl } from "../api/client";
import type { EngineInfo } from "../api/generated/EngineInfo";
import { Button } from "./ui";

type Status = "connecting" | "connected" | "disconnected" | "error";

/** One Guacamole instruction, lengths in code points. */
function encode(elements: string[]): string {
  return elements.map((e, i) => `${[...e].length}.${e}${i + 1 === elements.length ? ";" : ","}`).join("");
}

/**
 * A Guacamole tunnel over the daemon's ticketed WebSocket
 * (`/ws/guac/{vnc|spice}/{vm}`). The single-use ticket travels as the
 * WebSocket subprotocol, never in the URL; the daemon does the guacd
 * handshake, so the browser only sends its size first.
 */
function ticketTunnel(url: string, protocol: string, size: [number, number, number]): Guacamole.Tunnel {
  // The JS constructor is concrete; the types declare it abstract.
  const tunnel = new (Guacamole.Tunnel as unknown as new () => Guacamole.Tunnel)();
  // `setState`/`setUUID` exist on the JS object but are not in the types.
  const t = tunnel as Guacamole.Tunnel & { setState(s: number): void; setUUID(u: string): void };
  let ws: WebSocket | null = null;
  const parser = new Guacamole.Parser();
  parser.oninstruction = (opcode: string, args: unknown[]) => {
    if (opcode === "") {
      t.setUUID(String(args[0] ?? ""));
      t.setState(Guacamole.Tunnel.State.OPEN);
      return;
    }
    tunnel.oninstruction?.(opcode, args);
  };
  tunnel.connect = () => {
    ws = new WebSocket(url, [protocol]);
    ws.onopen = () => ws?.send(encode(["size", ...size.map(String)]));
    ws.onmessage = (e) => {
      try {
        parser.receive(String(e.data));
      } catch {
        tunnel.onerror?.(new Guacamole.Status(Guacamole.Status.Code.SERVER_ERROR, "bad data from the server"));
        ws?.close();
      }
    };
    ws.onclose = (e) => {
      if (e.code !== 1000 && e.code !== 1005) {
        tunnel.onerror?.(new Guacamole.Status(Guacamole.Status.Code.UPSTREAM_ERROR, e.reason || "connection closed"));
      }
      t.setState(Guacamole.Tunnel.State.CLOSED);
    };
  };
  tunnel.disconnect = () => ws?.close();
  tunnel.sendMessage = (...elements: unknown[]) => {
    if (ws?.readyState === WebSocket.OPEN) ws.send(encode(elements.map(String)));
  };
  return tunnel;
}

/**
 * The console through guacd (`vnc:guacd`, `spice:guacd`). Input is sent
 * only while this viewer holds control; the daemon also enforces it.
 */
export function GuacConsole({
  vmId,
  engine,
  watchOnly,
  controlling,
  onViewer,
  toolbar,
}: {
  vmId: string;
  engine: EngineInfo;
  watchOnly: boolean;
  controlling: boolean;
  onViewer: (id: number | null) => void;
  toolbar: React.ReactNode;
}) {
  const target = useRef<HTMLDivElement>(null);
  const client = useRef<Guacamole.Client | null>(null);
  const control = useRef(controlling);
  const [status, setStatus] = useState<Status>("connecting");
  const [message, setMessage] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [scale, setScale] = useState(true);
  control.current = controlling;

  useEffect(() => {
    const host = target.current;
    if (!host) return;
    let cancelled = false;
    let keyboard: Guacamole.Keyboard | null = null;
    setStatus("connecting");
    setMessage("");
    (async () => {
      try {
        const a = await api.attachDisplay(vmId, engine.id, watchOnly);
        if (cancelled) return;
        if (a.transport !== "websocket") throw new Error("this engine does not stream to the browser");
        onViewer(a.viewer_id);
        const dpr = window.devicePixelRatio || 1;
        const size: [number, number, number] = [
          Math.max(640, Math.round(host.clientWidth * dpr)),
          Math.max(480, Math.round(host.clientHeight * dpr)),
          Math.round(96 * dpr),
        ];
        const c = new Guacamole.Client(ticketTunnel(wsUrl(a.path), a.protocol, size));
        client.current = c;
        const el = c.getDisplay().getElement();
        host.replaceChildren(el);
        c.onstatechange = (s: number) => {
          if (s === 3) setStatus("connected");
          if (s === 5) setStatus((cur) => (cur === "error" ? cur : "disconnected"));
        };
        c.onerror = (st: Guacamole.Status) => {
          setStatus("error");
          setMessage(st.message || "Connection lost (or closed for being idle).");
        };
        const fit = () => {
          const d = c.getDisplay();
          const w = d.getWidth();
          const h = d.getHeight();
          if (!w || !h) return;
          d.scale(scale ? Math.min(host.clientWidth / w, host.clientHeight / h, 4) : 1);
        };
        c.getDisplay().onresize = fit;
        const mouse = new Guacamole.Mouse(el);
        const sendMouse = (st: Guacamole.Mouse.State) => {
          if (!control.current) return;
          // `true`: undo the display scale.
          c.sendMouseState(st, true);
        };
        mouse.onEach(["mousedown", "mouseup", "mousemove"], (e: Guacamole.Event) =>
          sendMouse((e as Guacamole.Mouse.Event).state),
        );
        keyboard = new Guacamole.Keyboard(host);
        keyboard.onkeydown = (k: number) => {
          if (control.current) c.sendKeyEvent(1, k);
          return !control.current;
        };
        keyboard.onkeyup = (k: number) => {
          if (control.current) c.sendKeyEvent(0, k);
        };
        c.connect("");
      } catch (e) {
        if (!cancelled) {
          setStatus("error");
          setMessage((e as Error).message);
        }
      }
    })();
    return () => {
      cancelled = true;
      if (keyboard) {
        keyboard.onkeydown = null;
        keyboard.onkeyup = null;
      }
      client.current?.disconnect();
      client.current = null;
      onViewer(null);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [vmId, engine.id, watchOnly, attempt]);

  useEffect(() => {
    const c = client.current;
    const host = target.current;
    if (!c || !host) return;
    const d = c.getDisplay();
    if (d.getWidth()) d.scale(scale ? Math.min(host.clientWidth / d.getWidth(), host.clientHeight / d.getHeight(), 4) : 1);
  }, [scale, status]);

  const keys = (syms: number[]) => {
    const c = client.current;
    if (!c || !control.current) return;
    syms.forEach((k) => c.sendKeyEvent(1, k));
    [...syms].reverse().forEach((k) => c.sendKeyEvent(0, k));
  };
  const keysEnabled = controlling && status === "connected";

  return (
    <div className="flex h-full min-h-0 flex-col gap-2">
      <div className="flex flex-wrap items-center gap-1 text-xs">
        <span
          className={`mr-2 inline-block h-2 w-2 rounded-full ${
            status === "connected" ? "bg-emerald-500" : status === "connecting" ? "bg-amber-400" : "bg-rose-500"
          }`}
          title={status}
        />
        {engine.caps.keys && (
          <>
            <Button variant="ghost" disabled={!keysEnabled} onClick={() => keys([0xffe3, 0xffe9, 0xffff])}>
              Ctrl+Alt+Del
            </Button>
            {[1, 2, 7].map((n) => (
              <Button key={n} variant="ghost" disabled={!keysEnabled} onClick={() => keys([0xffe3, 0xffe9, 0xffbd + n])}>
                Ctrl+Alt+F{n}
              </Button>
            ))}
          </>
        )}
        {engine.caps.scale && (
          <Button variant="ghost" onClick={() => setScale((s) => !s)}>
            {scale ? "1:1" : "Fit"}
          </Button>
        )}
        {engine.caps.fullscreen && (
          <Button variant="ghost" onClick={() => target.current?.requestFullscreen?.()}>
            Fullscreen
          </Button>
        )}
        {toolbar}
        {status !== "connected" && status !== "connecting" && <Button onClick={() => setAttempt((a) => a + 1)}>Reconnect</Button>}
        {message && <span className="ml-2 text-rose-600">{message}</span>}
      </div>
      <div ref={target} tabIndex={0} className="min-h-96 flex-1 overflow-hidden rounded bg-zinc-950 outline-none" />
    </div>
  );
}
