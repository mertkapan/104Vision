import { useEffect, useRef, useState } from "react";
import { Maximize2, Pause, Play } from "lucide-react";
import type { Translator } from "./i18n";

export const liveVertexSource = `#version 300 es
in vec2 aPosition;
out vec2 vUv;
void main() {
  vUv = aPosition * 0.5 + 0.5;
  gl_Position = vec4(aPosition, 0.0, 1.0);
}`;

export const liveFragmentSource = `#version 300 es
precision highp float;
uniform sampler2D uVideo;
uniform vec2 uSourceTexel;
uniform vec2 uDisplayToSource;
in vec2 vUv;
out vec4 outColor;
float luma(vec3 color) {
  return dot(color, vec3(0.2126, 0.7152, 0.0722));
}
vec2 chroma(vec3 color) {
  float y = luma(color);
  return vec2(0.5 + (color.b - y) * 0.5389, 0.5 + (color.r - y) * 0.6350);
}
vec3 fromYChroma(float y, vec2 c) {
  float cb = c.x - 0.5;
  float cr = c.y - 0.5;
  return vec3(y + 1.5748 * cr,
              y - 0.1873 * cb - 0.4681 * cr,
              y + 1.8556 * cb);
}
float catmullRomWeight(float value) {
  float x = abs(value);
  if (x <= 1.0) return 1.5 * x * x * x - 2.5 * x * x + 1.0;
  if (x < 2.0) return -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0;
  return 0.0;
}
vec4 catmullRomSample(vec2 uv) {
  ivec2 size = textureSize(uVideo, 0);
  vec2 position = clamp(uv * vec2(size) - 0.5, vec2(0.0), vec2(size - 1));
  ivec2 origin = ivec2(floor(position));
  vec2 fraction = fract(position);
  vec4 color = vec4(0.0);
  float weightSum = 0.0;
  for (int y = -1; y <= 2; y++) {
    float wy = catmullRomWeight(float(y) - fraction.y);
    for (int x = -1; x <= 2; x++) {
      float weight = catmullRomWeight(float(x) - fraction.x) * wy;
      ivec2 pixel = clamp(origin + ivec2(x, y), ivec2(0), size - 1);
      color += texelFetch(uVideo, pixel, 0) * weight;
      weightSum += weight;
    }
  }
  return color / max(weightSum, 0.0001);
}
void main() {
  vec4 centerSample = catmullRomSample(vUv);
  vec3 center = centerSample.rgb;
  vec3 left = texture(uVideo, vUv - vec2(uSourceTexel.x, 0.0)).rgb;
  vec3 right = texture(uVideo, vUv + vec2(uSourceTexel.x, 0.0)).rgb;
  vec3 up = texture(uVideo, vUv + vec2(0.0, uSourceTexel.y)).rgb;
  vec3 down = texture(uVideo, vUv - vec2(0.0, uSourceTexel.y)).rgb;
  float yCenter = luma(center);
  float yLeft = luma(left);
  float yRight = luma(right);
  float yUp = luma(up);
  float yDown = luma(down);
  float edge = abs(yLeft - yRight) + abs(yUp - yDown);
  float edgeStrength = smoothstep(0.025, 0.20, edge);
  float flatArea = 1.0 - edgeStrength;
  vec2 averageChroma = (chroma(left) + chroma(right) + chroma(up) + chroma(down)) * 0.25;
  // Reduce small chroma fluctuations in flat blocks while keeping source luma unchanged.
  vec2 cleanedChroma = mix(chroma(center), averageChroma, 0.18 * flatArea);
  // Add a restrained, edge-aware luma correction only when the preview enlarges the source.
  // Clamp to the local source range to avoid bright/dark ringing around subtitles and edges.
  float localAverage = (yLeft + yRight + yUp + yDown) * 0.25;
  float enlargement = clamp(max(uDisplayToSource.x, uDisplayToSource.y) - 1.0, 0.0, 2.0) * 0.5;
  float correctedY = yCenter + (yCenter - localAverage) * (0.16 * edgeStrength * enlargement);
  float localMin = min(yCenter, min(min(yLeft, yRight), min(yUp, yDown)));
  float localMax = max(yCenter, max(max(yLeft, yRight), max(yUp, yDown)));
  correctedY = clamp(correctedY, localMin, localMax);
  outColor = vec4(clamp(fromYChroma(correctedY, cleanedChroma), 0.0, 1.0), centerSample.a);
}`;

export function compileLiveShader(gl: WebGL2RenderingContext, type: number, source: string): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) throw new Error("WebGL shader oluşturulamadı.");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const message = gl.getShaderInfoLog(shader) || "WebGL shader derlenemedi.";
    gl.deleteShader(shader);
    throw new Error(message);
  }
  return shader;
}

function formatTime(seconds: number) {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const value = Math.floor(seconds);
  return `${Math.floor(value / 60)}:${String(value % 60).padStart(2, "0")}`;
}

export function LiveVideoPlayer({ src, width, height, autoPlay, onSourceError, t }: {
  src: string; width: number; height: number; autoPlay: boolean; onSourceError: (resumePlayback: boolean) => void; t: Translator;
}) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [measuredFps, setMeasuredFps] = useState(0);
  const [error, setError] = useState("");
  const [renderUnavailable, setRenderUnavailable] = useState(false);
  const sourceErrorRef = useRef(onSourceError);
  const playingRef = useRef(false);
  sourceErrorRef.current = onSourceError;

  useEffect(() => {
    const video = videoRef.current;
    const canvas = canvasRef.current;
    if (!video || !canvas) return;
    let frameCallback = 0;
    let raf = 0;
    let gl: WebGL2RenderingContext | null = null;
    let program: WebGLProgram | null = null;
    let texture: WebGLTexture | null = null;
    let buffer: WebGLBuffer | null = null;
    let observer: ResizeObserver | null = null;
    let disposed = false;
    let renderFailed = false;
    let hasFrameTexture = false;
    let measuredFrames = 0;
    let measuredFrom = 0;
    let uploadedWidth = 0;
    let uploadedHeight = 0;
    let videoUniform: WebGLUniformLocation | null = null;
    let texelUniform: WebGLUniformLocation | null = null;
    let displayScaleUniform: WebGLUniformLocation | null = null;

    const setPlayerError = (message: string) => {
      if (!disposed) setError(message);
    };
    const draw = () => {
      if (disposed || !gl || !program || !texture || video.readyState < HTMLMediaElement.HAVE_CURRENT_DATA) return;
      try {
        gl.useProgram(program);
        gl.activeTexture(gl.TEXTURE0);
        gl.bindTexture(gl.TEXTURE_2D, texture);
        gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 1);
        if (!hasFrameTexture || uploadedWidth !== video.videoWidth || uploadedHeight !== video.videoHeight) {
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, video);
          hasFrameTexture = true;
          uploadedWidth = video.videoWidth;
          uploadedHeight = video.videoHeight;
        } else {
          gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, gl.RGBA, gl.UNSIGNED_BYTE, video);
        }
        gl.uniform1i(videoUniform, 0);
        gl.uniform2f(texelUniform, 1 / video.videoWidth, 1 / video.videoHeight);
        gl.uniform2f(displayScaleUniform, canvas.width / video.videoWidth, canvas.height / video.videoHeight);
        gl.viewport(0, 0, canvas.width, canvas.height);
        gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
        const now = performance.now();
        if (measuredFrom === 0) measuredFrom = now;
        measuredFrames += 1;
        if (now - measuredFrom >= 1000) {
          setMeasuredFps(Math.round(measuredFrames * 1000 / (now - measuredFrom)));
          measuredFrames = 0;
          measuredFrom = now;
        }
      } catch (reason) {
        renderFailed = true;
        setRenderUnavailable(true);
        setPlayerError(`Canlı WebGL önizlemesi durdu: ${reason instanceof Error ? reason.message : String(reason)}`);
      }
    };
    const schedule = () => {
      if (disposed || renderFailed || video.paused || video.ended) return;
      if ("requestVideoFrameCallback" in video) {
        frameCallback = video.requestVideoFrameCallback(() => { draw(); schedule(); });
      } else {
        raf = window.requestAnimationFrame(() => { draw(); schedule(); });
      }
    };
    const resize = () => {
      const bounds = canvas.getBoundingClientRect();
      const ratio = Math.min(window.devicePixelRatio || 1, 1.5);
      const targetWidth = Math.max(1, Math.round(bounds.width * ratio));
      const targetHeight = Math.max(1, Math.round(bounds.height * ratio));
      if (targetWidth * targetHeight > 2_100_000) {
        const scale = Math.sqrt(2_100_000 / (targetWidth * targetHeight));
        canvas.width = Math.floor(targetWidth * scale);
        canvas.height = Math.floor(targetHeight * scale);
      } else {
        canvas.width = targetWidth;
        canvas.height = targetHeight;
      }
      if (gl) gl.viewport(0, 0, canvas.width, canvas.height);
      draw();
    };
    const onLoaded = () => { setDuration(video.duration || 0); resize(); draw(); };
    const onPlay = () => { playingRef.current = true; setPlaying(true); schedule(); };
    const onPause = () => {
      playingRef.current = false;
      setPlaying(false);
      if (frameCallback && "cancelVideoFrameCallback" in video) video.cancelVideoFrameCallback(frameCallback);
      window.cancelAnimationFrame(raf);
      frameCallback = 0;
      raf = 0;
    };
    const onTime = () => setTime(video.currentTime || 0);
    const onEnded = () => { setPlaying(false); setTime(video.duration || 0); };
    const onError = () => {
      setPlayerError(t("codecRejected"));
      sourceErrorRef.current(playingRef.current || autoPlay);
    };

    video.addEventListener("loadedmetadata", onLoaded);
    video.addEventListener("loadeddata", draw);
    video.addEventListener("play", onPlay);
    video.addEventListener("pause", onPause);
    video.addEventListener("timeupdate", onTime);
    video.addEventListener("ended", onEnded);
    video.addEventListener("error", onError);

    try {
      gl = canvas.getContext("webgl2", { alpha: true, antialias: false, powerPreference: "high-performance" });
      if (!gl) throw new Error("WebGL2 kullanılamıyor. Yüksek kalite render kipini kullanabilirsin.");
      const vertex = compileLiveShader(gl, gl.VERTEX_SHADER, liveVertexSource);
      const fragment = compileLiveShader(gl, gl.FRAGMENT_SHADER, liveFragmentSource);
      program = gl.createProgram();
      if (!program) throw new Error("WebGL programı oluşturulamadı.");
      gl.attachShader(program, vertex);
      gl.attachShader(program, fragment);
      gl.linkProgram(program);
      gl.deleteShader(vertex);
      gl.deleteShader(fragment);
      if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program) || "WebGL programı bağlanamadı.");
      texture = gl.createTexture();
      buffer = gl.createBuffer();
      if (!texture || !buffer) throw new Error("WebGL kaynakları oluşturulamadı.");
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
      gl.useProgram(program);
      videoUniform = gl.getUniformLocation(program, "uVideo");
      texelUniform = gl.getUniformLocation(program, "uSourceTexel");
      displayScaleUniform = gl.getUniformLocation(program, "uDisplayToSource");
      const position = gl.getAttribLocation(program, "aPosition");
      gl.enableVertexAttribArray(position);
      gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
      resize();
      observer = new ResizeObserver(resize);
      observer.observe(canvas);
      video.src = src;
      video.load();
      if (autoPlay) {
        playingRef.current = true;
        void video.play().catch((reason) => {
          if (!video.error) {
            playingRef.current = false;
            setPlayerError(t("videoStartError").replace("{reason}", reason instanceof Error ? reason.message : String(reason)));
          }
        });
      }
      setError("");
    } catch (reason) {
      setPlayerError(reason instanceof Error ? reason.message : String(reason));
      setRenderUnavailable(true);
      video.src = src;
      video.load();
    }

    return () => {
      disposed = true;
      video.pause();
      video.removeAttribute("src");
      video.load();
      video.removeEventListener("loadedmetadata", onLoaded);
      video.removeEventListener("loadeddata", draw);
      video.removeEventListener("play", onPlay);
      video.removeEventListener("pause", onPause);
      video.removeEventListener("timeupdate", onTime);
      video.removeEventListener("ended", onEnded);
      video.removeEventListener("error", onError);
      observer?.disconnect();
      if (frameCallback && "cancelVideoFrameCallback" in video) video.cancelVideoFrameCallback(frameCallback);
      window.cancelAnimationFrame(raf);
      if (gl) {
        if (texture) gl.deleteTexture(texture);
        if (buffer) gl.deleteBuffer(buffer);
        if (program) gl.deleteProgram(program);
      }
    };
  }, [src, autoPlay]);

  const togglePlayback = async () => {
    const video = videoRef.current;
    if (!video) return;
    try {
      if (video.paused) await video.play();
      else video.pause();
    } catch (reason) {
      setError(t("videoStartError").replace("{reason}", reason instanceof Error ? reason.message : String(reason)));
    }
  };

  const toggleFullscreen = async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await containerRef.current?.requestFullscreen();
    } catch (reason) {
      setError(t("fullscreenError").replace("{reason}", reason instanceof Error ? reason.message : String(reason)));
    }
  };

  return (
    <div className="live-video-player" ref={containerRef} style={{ aspectRatio: `${width} / ${height}` }}>
      <video ref={videoRef} className={`live-video-source ${renderUnavailable ? "visible-fallback" : ""}`} playsInline preload="metadata" aria-label={t("liveVideoSourceAlt")} />
      {!renderUnavailable && <canvas ref={canvasRef} className="live-video-canvas" aria-label={t("liveCanvasAria")} />}
      {error && <div className={`live-video-overlay-error ${renderUnavailable ? "render-fallback" : ""}`} role="alert">{error}</div>}
      <span className="live-preview-fps">{t("previewFps").replace("{fps}", String(measuredFps))}</span>
      <div className="live-video-controls">
        <button onClick={() => void togglePlayback()} aria-label={playing ? t("pause") : t("play")}>{playing ? <Pause size={16} /> : <Play size={16} />}</button>
        <span>{formatTime(time)}</span>
        <input type="range" min={0} max={duration || 0} step={0.05} value={Math.min(time, duration || 0)} aria-label={t("seekVideo")} onChange={(event) => { const video = videoRef.current; if (video) video.currentTime = Number(event.target.value); }} />
        <span>{formatTime(duration)}</span>
        <button onClick={() => void toggleFullscreen()} aria-label={t("fullscreen")}><Maximize2 size={15} /></button>
      </div>
    </div>
  );
}
