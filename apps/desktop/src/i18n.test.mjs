import assert from "node:assert/strict";
import test from "node:test";
import { translate } from "./i18n.ts";

test("core media workflow is available in Turkish, English, and Azerbaijani", () => {
  for (const locale of ["tr", "en", "az"]) {
    assert.ok(translate(locale, "home"));
    assert.ok(translate(locale, "photo"));
    assert.ok(translate(locale, "livePreview"));
    assert.ok(translate(locale, "render"));
    assert.ok(translate(locale, "language"));
  }
  assert.equal(translate("en", "home"), "Home");
  assert.equal(translate("az", "livePreview"), "Canlı önizləmə");
});

test("video workflow guidance is translated in all supported locales", () => {
  const keys = [
    "videoIntro", "videoModes", "autoAnalysisDescription", "liveDescription", "localPlaybackUnavailable",
    "hdrLiveUnavailable", "fullRenderDescription", "frameGenerationDescription", "hdrBlocked", "timestampCopy",
    "selectVideoToRender", "startRenderAction", "resolution", "frameRate", "colorBitDepth", "durationAudio",
    "videoPlayback", "play", "pause", "seekVideo", "previewFps", "codecRejected", "liveStreamError",
    "ffmpegFallbackNotice", "ffmpegFallbackDetail", "liveCpuFallbackNotice",
  ];
  for (const key of keys) {
    const tr = translate("tr", key);
    const en = translate("en", key);
    const az = translate("az", key);
    assert.ok([tr, en, az].every((value) => value.length >= 3 && value !== key), `${key} should have useful copy in all locales`);
    assert.notEqual(en, tr, `${key} should have an English translation`);
  }
  assert.match(translate("en", "localPlaybackUnavailable"), /platform/i);
  assert.match(translate("az", "hdrBlocked"), /HDR/);
  assert.match(translate("tr", "liveDescription"), /Catmull–Rom bicubic/);
  assert.match(translate("en", "liveDescription"), /Catmull–Rom bicubic/);
  assert.match(translate("az", "liveDescription"), /Catmull–Rom bicubic/);
});
