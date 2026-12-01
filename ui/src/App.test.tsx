// @vitest-environment jsdom
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { App, type Snapshot, type Stats } from "./App";

const HD = { width: 1920, height: 1080, fpsNum: 60000, fpsDen: 1001 };

const streaming: Snapshot = {
  devices: [{ id: "4ks", name: "Game Capture 4K S", modes: [HD] }],
  settings: { device: "4ks", mode: HD, gameFps: "auto", hdrSource: false },
  streaming: true,
  fullscreen: false,
  offered: ["x2"],
  multiplier: "x2",
  gameFps: 30,
  outputFps: 60,
  outputSize: [1280, 720],
  frameGenUnavailable: null,
  noAudio: null,
  errors: { capture: null, frameGen: null },
};

const idle: Snapshot = {
  ...streaming,
  devices: [],
  settings: { ...streaming.settings, device: null, mode: null },
  streaming: false,
  offered: [],
  multiplier: "off",
  gameFps: null,
  outputFps: null,
  outputSize: null,
};

afterEach(async () => {
  cleanup();
  // Unlistening is asynchronous and needs the mocks still in place.
  await new Promise((done) => setTimeout(done));
  clearMocks();
});

async function open(initial: Snapshot, reject?: string) {
  const calls: [string, unknown][] = [];
  mockIPC(
    (command, args) => {
      if (command === "list_devices") return initial;
      calls.push([command, args]);
      if (reject) throw reject;
    },
    { shouldMockEvents: true },
  );
  render(<App />);
  await screen.findByRole("button", { name: /fullscreen/i });
  return calls;
}

const send = (event: string, payload: unknown) =>
  act(() => emit(event, payload));

const select = (name: string) =>
  screen.getByRole<HTMLSelectElement>("combobox", { name });
const button = (name: string) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const options = (name: string) =>
  [...select(name).options].filter((o) => !o.disabled).map((o) => o.text);
const value = (name: string) => screen.getByLabelText(name).textContent;

test("only the offered choices are selectable", async () => {
  await open(streaming);
  expect(options("Device")).toEqual(["Game Capture 4K S"]);
  expect(options("Capture mode")).toEqual(["1920×1080 @ 59.94 fps"]);
  expect(options("Game frame rate")).toEqual(["Auto", "30", "40", "60"]);
  expect(options("Frame generation")).toEqual(["Off", "x2"]);
  expect(screen.queryByRole("spinbutton")).toBeNull();
  expect(screen.queryByRole("textbox")).toBeNull();
});

test("unavailable settings are shown disabled", async () => {
  await open(idle);
  screen.getByText("No capture device found.");
  expect(select("Device").disabled).toBe(true);
  expect(select("Capture mode").disabled).toBe(true);
  expect(select("Frame generation").disabled).toBe(true);
  expect(button("Start").disabled).toBe(true);
  expect(button("Fullscreen").disabled).toBe(true);
  expect(value("Output frame rate")).toBe("—");
});

test("output is read-only and follows the state event", async () => {
  await open(streaming);
  expect(value("Output frame rate")).toBe("60 fps");
  expect(value("Output resolution")).toBe("1280×720");
  await send("state", { ...streaming, multiplier: "off", outputFps: 30 });
  expect(value("Output frame rate")).toBe("30 fps");
  expect(select("Frame generation").value).toBe("off");
});

test("each setting sends its command", async () => {
  const calls = await open(streaming);
  const change = (name: string, to: string) =>
    fireEvent.change(select(name), { target: { value: to } });
  change("Device", "4ks");
  change("Capture mode", select("Capture mode").options[1].value);
  change("Game frame rate", "40");
  change("Frame generation", "off");
  fireEvent.click(screen.getByRole("checkbox", { name: "Source is HDR" }));
  fireEvent.click(screen.getByRole("button", { name: "Fullscreen" }));
  expect(calls).toEqual([
    ["set_source", { id: "4ks" }],
    ["set_capture_mode", { mode: HD }],
    ["set_game_fps", { fps: "40" }],
    ["set_frame_gen", { multiplier: "off" }],
    ["set_hdr_source", { hdr: true }],
    ["set_fullscreen", { fullscreen: true }],
  ]);
});

test("the button stops a stream and starts a selected source", async () => {
  const calls = await open(streaming);
  fireEvent.click(button("Stop"));
  await send("state", { ...streaming, streaming: false });
  expect(button("Start").disabled).toBe(false);
  fireEvent.click(button("Start"));
  expect(calls.map(([command]) => command)).toEqual(["stop", "start"]);
  // The saved device is unplugged: nothing to start.
  await send("state", { ...streaming, streaming: false, devices: [] });
  expect(button("Start").disabled).toBe(true);
});

test("stats follow the stats event and empty when the stream stops", async () => {
  await open(streaming);
  expect(value("Capture")).toBe("—");
  const stats: Stats = {
    captureFps: 59.94,
    gameFps: 30,
    outputFps: 59.9,
    latencyMs: 41.2,
    repeatedFrames: 3,
  };
  await send("stats", stats);
  expect(value("Capture")).toBe("60 fps");
  expect(value("Game")).toBe("30 fps");
  expect(value("Shown")).toBe("60 fps");
  expect(value("Added latency")).toBe("41 ms");
  expect(value("Repeated frames")).toBe("3");
  await send("stats", null);
  expect(value("Capture")).toBe("—");
});

test("errors show and clear with the error event", async () => {
  await open(streaming);
  expect(screen.queryByRole("alert")).toBeNull();
  const capture = "The capture device was disconnected.";
  await send("error", { capture, frameGen: null });
  expect(screen.getByRole("alert").textContent).toBe(capture);
  await send("error", { capture: null, frameGen: null });
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a rejected command is shown", async () => {
  await open(streaming, "That multiplier does not fit this display.");
  fireEvent.change(select("Frame generation"), { target: { value: "off" } });
  expect((await screen.findByRole("alert")).textContent).toBe(
    "That multiplier does not fit this display.",
  );
});

test("a stream without sound says why", async () => {
  await open(streaming);
  expect(screen.queryByText("This capture device has no audio.")).toBeNull();
  await send("state", {
    ...streaming,
    noAudio: "This capture device has no audio.",
  });
  screen.getByText("This capture device has no audio.");
});
