import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState, type ReactNode } from "react";

type Mode = { width: number; height: number; fpsNum: number; fpsDen: number };
type Multiplier = "off" | "x2" | "x3" | "x4";
type GameFps = "auto" | "30" | "40" | "60";
type Errors = { capture: string | null; frameGen: string | null };

// Mirrors `Snapshot` and `Stats` in src-tauri/src/control.rs.
export type Snapshot = {
  devices: { id: string; name: string; modes: Mode[] }[];
  settings: {
    device: string | null;
    mode: Mode | null;
    gameFps: GameFps;
    hdrSource: boolean;
  };
  streaming: boolean;
  fullscreen: boolean;
  offered: Multiplier[];
  multiplier: Multiplier;
  gameFps: number | null;
  outputFps: number | null;
  outputSize: [number, number] | null;
  frameGenUnavailable: string | null;
  /** Why the stream has no sound, while streaming. */
  noAudio: string | null;
  errors: Errors;
};
export type Stats = {
  captureFps: number;
  gameFps: number;
  outputFps: number;
  latencyMs: number;
  repeatedFrames: number;
};

const label = (m: Mode) =>
  `${m.width}×${m.height} @ ${+(m.fpsNum / m.fpsDen).toFixed(2)} fps`;
const key = (m: Mode) => `${m.width}x${m.height}:${m.fpsNum}/${m.fpsDen}`;

export function App() {
  const [view, setView] = useState<Snapshot | null>(null);
  const [stats, setStats] = useState<Stats | null>(null);
  const [rejected, setRejected] = useState<string | null>(null);

  useEffect(() => {
    const subscriptions = [
      listen<Snapshot>("state", (e) => setView(e.payload)),
      listen<Stats | null>("stats", (e) => setStats(e.payload)),
      listen<Errors>("error", (e) =>
        setView((v) => v && { ...v, errors: e.payload }),
      ),
    ];
    // Ask only once listening, so no change falls between the two.
    Promise.all(subscriptions)
      .then(() => invoke<Snapshot>("list_devices"))
      .then(setView, (e) => setRejected(String(e)));
    return () => subscriptions.forEach((s) => void s.then((stop) => stop()));
  }, []);

  const send = (command: string, args: Record<string, unknown>) =>
    invoke(command, args).then(
      () => setRejected(null),
      (e) => setRejected(String(e)),
    );

  if (!view) return <main>{rejected && <p role="alert">{rejected}</p>}</main>;

  const { settings, devices } = view;
  const modes = devices.find((d) => d.id === settings.device)?.modes ?? [];
  const mode = modes.find(
    (m) => settings.mode && key(m) === key(settings.mode),
  );
  const errors = [rejected, view.errors.capture, view.errors.frameGen];

  return (
    <main>
      {errors.map(
        (e, i) =>
          e && (
            <p role="alert" key={i}>
              {e}
            </p>
          ),
      )}
      {devices.length === 0 && <p>No capture device found.</p>}

      <Field name="Device">
        <select
          value={
            devices.some((d) => d.id === settings.device)
              ? settings.device!
              : ""
          }
          disabled={devices.length === 0}
          onChange={(e) => send("set_source", { id: e.target.value })}
        >
          <option value="" disabled>
            Choose a device
          </option>
          {devices.map((d) => (
            <option key={d.id} value={d.id}>
              {d.name}
            </option>
          ))}
        </select>
      </Field>

      <Field name="Capture mode">
        <select
          value={mode ? key(mode) : ""}
          disabled={modes.length === 0}
          onChange={(e) =>
            send("set_capture_mode", {
              mode: modes.find((m) => key(m) === e.target.value),
            })
          }
        >
          <option value="" disabled>
            Choose a mode
          </option>
          {modes.map((m) => (
            <option key={key(m)} value={key(m)}>
              {label(m)}
            </option>
          ))}
        </select>
      </Field>

      <Field name="Game frame rate">
        <select
          value={settings.gameFps}
          onChange={(e) => send("set_game_fps", { fps: e.target.value })}
        >
          <option value="auto">Auto</option>
          <option value="30">30</option>
          <option value="40">40</option>
          <option value="60">60</option>
        </select>
      </Field>

      <Field name="Source is HDR">
        <input
          type="checkbox"
          checked={settings.hdrSource}
          onChange={(e) => send("set_hdr_source", { hdr: e.target.checked })}
        />
      </Field>

      <Field name="Frame generation">
        <select
          value={view.multiplier}
          disabled={view.offered.length === 0}
          onChange={(e) =>
            send("set_frame_gen", { multiplier: e.target.value })
          }
        >
          {(["off", ...view.offered] as const).map((m) => (
            <option key={m} value={m}>
              {m === "off" ? "Off" : m}
            </option>
          ))}
        </select>
      </Field>
      {view.frameGenUnavailable && <p>{view.frameGenUnavailable}</p>}
      {view.noAudio && <p>{view.noAudio}</p>}

      <button
        disabled={!view.streaming && !mode}
        onClick={() => send(view.streaming ? "stop" : "start", {})}
      >
        {view.streaming ? "Stop" : "Start"}
      </button>{" "}
      <button
        disabled={!view.streaming}
        onClick={() =>
          send("set_fullscreen", { fullscreen: !view.fullscreen })
        }
      >
        {view.fullscreen ? "Leave fullscreen" : "Fullscreen"}
      </button>

      <dl>
        <Value name="Output frame rate" unit="fps" value={view.outputFps} />
        <Value
          name="Output resolution"
          value={view.outputSize?.join("×") ?? null}
        />
        <Value name="Capture" unit="fps" value={round(stats?.captureFps)} />
        <Value name="Game" unit="fps" value={stats?.gameFps ?? null} />
        <Value name="Shown" unit="fps" value={round(stats?.outputFps)} />
        <Value name="Added latency" unit="ms" value={round(stats?.latencyMs)} />
        <Value name="Repeated frames" value={stats?.repeatedFrames ?? null} />
      </dl>
    </main>
  );
}

const round = (n: number | undefined) => (n === undefined ? null : Math.round(n));

function Field({ name, children }: { name: string; children: ReactNode }) {
  return (
    <label>
      <span>{name}</span>
      {children}
    </label>
  );
}

function Value(props: {
  name: string;
  value: number | string | null;
  unit?: string;
}) {
  return (
    <>
      <dt>{props.name}</dt>
      <dd aria-label={props.name}>
        {props.value === null
          ? "—"
          : [props.value, props.unit].filter(Boolean).join(" ")}
      </dd>
    </>
  );
}
