import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";

const plugin = fileURLToPath(new URL("../plugins/patch.streamer/", import.meta.url));
const read = name => readFileSync(join(plugin, name), "utf8");
const model = {};
runInNewContext(read("Model.js").replace(/^\.pragma library\s*/, ""), model);

test("Twitch uses its own key and secure ingest, preserving custom RTMP", () => {
  const form = { kind: "twitch", target: "rtmps://other.test/live", key: "custom",
    password: "radio", twitchKey: " twitch-test\n", source: "device:patch.aux1",
    picture: "none", preset: "1080p60" };
  assert.ok(model.validKind("twitch"));
  assert.equal(model.missingSetting("twitch", form.target, " "), "key");
  assert.equal(model.missingSetting("twitch", "", form.twitchKey), "");
  const out = model.buildStartPayload(form);
  assert.equal(out.kind, "rtmp");
  assert.equal(out.target, "rtmps://ingest.global-contribute.live-video.net/app");
  assert.equal(out.key, "twitch-test");
  assert.equal(out.password, "");
  assert.equal(out.codec, "aac");
  assert.equal(out.picture, "output:STREAM");
  assert.equal(out.video_preset, form.preset);
  assert.equal(out.source, form.source);
  assert.equal(model.buildStartPayload({...form, twitchKey: ""}).key, "");
  const custom = model.buildStartPayload({...form, kind: "rtmp"});
  assert.equal(custom.key, form.key);
  assert.equal(custom.target, form.target);
  assert.ok(!JSON.stringify(custom).includes("twitch-test"));
});

test("separate private keys survive save and reload", () => {
  const state = mkdtempSync(join(tmpdir(), "streamer-test-"));
  try {
    const keys = {rtmpKey: "custom", twitchKey: "fixture", srtPassphrase: "srt", icecastPassword: "radio"};
    const env = {...process.env, XDG_STATE_HOME: state, PATCH_STREAMER_SECRETS: JSON.stringify(keys)};
    const helper = mode => execFileSync("python3", [join(plugin, "helper.py"), mode], {env});
    helper("secrets-save");
    assert.deepEqual(JSON.parse(helper("secrets-load")), keys);
    assert.equal(statSync(join(state, "patch-streamer/secrets.json")).mode & 0o777, 0o600);
    const panel = read("Panel.qml");
    assert.doesNotMatch(panel.slice(panel.indexOf("function saveSettings"), panel.indexOf("function saveSecrets")), /twitchKey/);
  } finally {
    rmSync(state, {recursive: true, force: true});
  }
});
