import assert from "node:assert/strict";
import test from "node:test";
import { parseYouTubeVideoId } from "./youtube.ts";

const videoId = "dQw4w9WgXcQ";

test("accepts the supported secure YouTube video URL formats", () => {
  for (const url of [
    `https://www.youtube.com/watch?v=${videoId}`,
    `https://m.youtube.com/watch?v=${videoId}&si=share-token`,
    `https://youtu.be/${videoId}`,
    `https://www.youtube.com/shorts/${videoId}`,
    `https://www.youtube.com/live/${videoId}`,
    `https://www.youtube.com/embed/${videoId}`,
  ]) assert.equal(parseYouTubeVideoId(url), videoId, url);
});

test("rejects insecure, malformed, and non-YouTube URLs", () => {
  for (const url of [
    "",
    `http://www.youtube.com/watch?v=${videoId}`,
    `https://youtube.com.evil.invalid/watch?v=${videoId}`,
    `https://evil.invalid/?url=https://youtube.com/watch?v=${videoId}`,
    `https://www.youtube.com/watch?v=short`,
    `https://www.youtube.com/watch?v=${videoId}extra`,
    `https://user@www.youtube.com/watch?v=${videoId}`,
    `https://youtu.be/${videoId}/extra`,
  ]) assert.equal(parseYouTubeVideoId(url), null, url);
});
