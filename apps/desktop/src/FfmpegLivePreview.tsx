import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { Maximize2, Pause, Play } from "lucide-react";
import { compileLiveShader, liveFragmentSource, liveVertexSource } from "./LiveVideoPlayer";
import type { Translator } from "./i18n";

type LivePreviewFrame = {
  requestId: string;
  frameIndex: number;
  fps: number;
  jpegBase64: string;
};

function formatTime(seconds: number) {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const value = Math.floor(seconds);
  return `${Math.floor(value / 60)}:${String(value % 60).padStart(2, "0")}`;
}

export function FfmpegLivePreview({ path, width, height, duration, autoPlay, t }: {
  path: string; width: number; height: number; duration: number; autoPlay: boolean; t: Translator;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const requestRef = useRef("");
  const unlistenRef = useRef<(() => void) | null>(null);
  const positionRef = useRef(0);
  const baseTimeRef = useRef(0);
  const drawingFrameRef = useRef(false);
  const pendingFrameRef = useRef<LivePreviewFrame | null>(null);
  const streamFinishedRef = useRef<{ requestId: string; totalFrames: number } | null>(null);
  const drawnFrameIndexRef = useRef(0);
  const lastFrameSrcRef = useRef("");
  const measurementRef = useRef({ last: 0, frames: 0 });
  const textureRef = useRef<WebGLTexture | null>(null);
  const glRef = useRef<WebGL2RenderingContext | null>(null);
  const canvas2dRef = useRef<CanvasRenderingContext2D | null>(null);
  const programRef = useRef<WebGLProgram | null>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [measuredFps, setMeasuredFps] = useState(0);
  const [error, setError] = useState("");
  const [rendererNotice, setRendererNotice] = useState("");

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let vertex: WebGLShader | null = null;
    let fragment: WebGLShader | null = null;
    let buffer: WebGLBuffer | null = null;
    const resize = () => {
      const bounds = canvas.getBoundingClientRect();
      const ratio = Math.min(window.devicePixelRatio || 1, 1.5);
      let targetWidth = Math.max(1, Math.round(bounds.width * ratio));
      let targetHeight = Math.max(1, Math.round(bounds.height * ratio));
      if (targetWidth * targetHeight > 2_100_000) {
        const scale = Math.sqrt(2_100_000 / (targetWidth * targetHeight));
        targetWidth = Math.floor(targetWidth * scale);
        targetHeight = Math.floor(targetHeight * scale);
      }
      canvas.width = targetWidth;
      canvas.height = targetHeight;
      glRef.current?.viewport(0, 0, targetWidth, targetHeight);
      if (canvas2dRef.current) {
        canvas2dRef.current.imageSmoothingEnabled = true;
        canvas2dRef.current.imageSmoothingQuality = "high";
      }
    };
    try {
      const gl = canvas.getContext("webgl2", { alpha: true, antialias: false, powerPreference: "high-performance" });
      if (!gl) {
        const context = canvas.getContext("2d", { alpha: true });
        if (!context) throw new Error(t("webglUnavailable"));
        canvas2dRef.current = context;
        resize();
        context.imageSmoothingEnabled = true;
        context.imageSmoothingQuality = "high";
        const observer = new ResizeObserver(resize);
        observer.observe(canvas);
        setRendererNotice(t("liveCpuFallbackNotice"));
        measurementRef.current.last = performance.now();
        return () => {
          observer.disconnect();
          canvas2dRef.current = null;
        };
      }
      glRef.current = gl;
      vertex = compileLiveShader(gl, gl.VERTEX_SHADER, liveVertexSource);
      fragment = compileLiveShader(gl, gl.FRAGMENT_SHADER, liveFragmentSource);
      const program = gl.createProgram();
      if (!program) throw new Error("Canlı kare shader programı oluşturulamadı.");
      gl.attachShader(program, vertex);
      gl.attachShader(program, fragment);
      gl.linkProgram(program);
      if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program) || "Canlı kare shader bağlanamadı.");
      programRef.current = program;
      const texture = gl.createTexture();
      buffer = gl.createBuffer();
      if (!texture || !buffer) throw new Error("Canlı kare GPU kaynakları oluşturulamadı.");
      textureRef.current = texture;
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
      gl.useProgram(program);
      const position = gl.getAttribLocation(program, "aPosition");
      gl.enableVertexAttribArray(position);
      gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
      resize();
      const observer = new ResizeObserver(resize);
      observer.observe(canvas);
      canvas.addEventListener("webglcontextlost", (event) => {
        event.preventDefault();
        setError(t("liveContextLost"));
      });
      measurementRef.current.last = performance.now();
      return () => {
        observer.disconnect();
        gl.deleteTexture(texture);
        gl.deleteBuffer(buffer);
        gl.deleteProgram(program);
        gl.deleteShader(vertex);
        gl.deleteShader(fragment);
        glRef.current = null;
        canvas2dRef.current = null;
        programRef.current = null;
        textureRef.current = null;
      };
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
    return () => {
      if (glRef.current && buffer) glRef.current.deleteBuffer(buffer);
      if (glRef.current && vertex) glRef.current.deleteShader(vertex);
      if (glRef.current && fragment) glRef.current.deleteShader(fragment);
      if (glRef.current && textureRef.current) glRef.current.deleteTexture(textureRef.current);
      if (glRef.current && programRef.current) glRef.current.deleteProgram(programRef.current);
      glRef.current = null;
      canvas2dRef.current = null;
      programRef.current = null;
      textureRef.current = null;
    };
  }, []);

  const drawFrame = async (frame: LivePreviewFrame) => {
    if (requestRef.current !== frame.requestId) return;
    const src = `data:image/jpeg;base64,${frame.jpegBase64}`;
    lastFrameSrcRef.current = src;
    const gl = glRef.current;
    const canvas = canvasRef.current;
    const texture = textureRef.current;
    const program = programRef.current;
    const context2d = canvas2dRef.current;
    if (canvas && ((gl && texture && program) || context2d)) {
      try {
        const image = new Image();
        image.src = src;
        await image.decode();
        if (requestRef.current !== frame.requestId) return;
        if (gl && texture && program) {
          gl.useProgram(program);
          gl.activeTexture(gl.TEXTURE0);
          gl.bindTexture(gl.TEXTURE_2D, texture);
          gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 1);
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
          gl.uniform1i(gl.getUniformLocation(program, "uVideo"), 0);
          gl.uniform2f(gl.getUniformLocation(program, "uSourceTexel"), 1 / image.naturalWidth, 1 / image.naturalHeight);
          gl.uniform2f(gl.getUniformLocation(program, "uDisplayToSource"), canvas.width / image.naturalWidth, canvas.height / image.naturalHeight);
          gl.viewport(0, 0, canvas.width, canvas.height);
          gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
        } else if (context2d) {
          context2d.clearRect(0, 0, canvas.width, canvas.height);
          context2d.drawImage(image, 0, 0, canvas.width, canvas.height);
        }
        measurementRef.current.frames += 1;
        const now = performance.now();
        if (now - measurementRef.current.last >= 1000) {
          setMeasuredFps(Math.round(measurementRef.current.frames * 1000 / (now - measurementRef.current.last)));
          measurementRef.current.frames = 0;
          measurementRef.current.last = now;
        }
      } catch (reason) {
        setError(t("liveShaderError").replace("{reason}", reason instanceof Error ? reason.message : String(reason)));
      }
    }
    positionRef.current = Math.min(duration || Number.MAX_SAFE_INTEGER, baseTimeRef.current + frame.frameIndex / frame.fps);
    setTime(positionRef.current);
  };

  const finishIfReady = (requestId: string) => {
    const finished = streamFinishedRef.current;
    if (!finished || finished.requestId !== requestId || drawnFrameIndexRef.current < finished.totalFrames) return;
    streamFinishedRef.current = null;
    if (requestRef.current === requestId) requestRef.current = "";
    unlistenRef.current?.();
    unlistenRef.current = null;
    positionRef.current = duration;
    setTime(duration);
    setPlaying(false);
  };

  const drawPendingFrame = () => {
    if (drawingFrameRef.current) return;
    const frame = pendingFrameRef.current;
    if (!frame) return;
    pendingFrameRef.current = null;
    drawingFrameRef.current = true;
    void drawFrame(frame).finally(() => {
      drawnFrameIndexRef.current = Math.max(drawnFrameIndexRef.current, frame.frameIndex);
      drawingFrameRef.current = false;
      if (pendingFrameRef.current) drawPendingFrame();
      else finishIfReady(frame.requestId);
    });
  };

  const pause = async () => {
    const requestId = requestRef.current;
    if (!requestId) return;
    requestRef.current = "";
    pendingFrameRef.current = null;
    streamFinishedRef.current = null;
    unlistenRef.current?.();
    unlistenRef.current = null;
    setPlaying(false);
    try { await invoke<boolean>("cancel_process", { requestId }); } catch { /* process may have already ended */ }
  };

  const play = async () => {
    if (requestRef.current) return;
    const requestId = crypto.randomUUID();
    requestRef.current = requestId;
    pendingFrameRef.current = null;
    streamFinishedRef.current = null;
    drawnFrameIndexRef.current = 0;
    baseTimeRef.current = positionRef.current >= duration ? 0 : positionRef.current;
    positionRef.current = baseTimeRef.current;
    setTime(baseTimeRef.current);
    setError("");
    setPlaying(true);
    try {
      const unlisten = await listen<LivePreviewFrame>("live-preview-frame", (event) => {
        if (requestRef.current !== event.payload.requestId) return;
        pendingFrameRef.current = event.payload;
        drawPendingFrame();
      });
      if (requestRef.current !== requestId) { unlisten(); return; }
      unlistenRef.current = unlisten;
      const totalFrames = await invoke<number>("stream_live_preview", { requestId, path, startSecs: baseTimeRef.current });
      if (requestRef.current === requestId) {
        streamFinishedRef.current = { requestId, totalFrames };
        finishIfReady(requestId);
      }
    } catch (reason) {
      if (requestRef.current === requestId) {
        requestRef.current = "";
        pendingFrameRef.current = null;
        streamFinishedRef.current = null;
        unlistenRef.current?.();
        unlistenRef.current = null;
        setPlaying(false);
        setError(t("liveStreamError").replace("{reason}", reason instanceof Error ? reason.message : String(reason)));
      }
    }
  };

  useEffect(() => {
    if (autoPlay) void play();
  }, [autoPlay, path]);

  useEffect(() => () => {
    const requestId = requestRef.current;
    requestRef.current = "";
    unlistenRef.current?.();
    if (requestId) void invoke<boolean>("cancel_process", { requestId });
  }, []);

  const toggleFullscreen = async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await containerRef.current?.requestFullscreen();
    } catch (reason) { setError(t("fullscreenError").replace("{reason}", reason instanceof Error ? reason.message : String(reason))); }
  };

  return (
    <div className="live-video-player" ref={containerRef} style={{ aspectRatio: `${width} / ${height}` }}>
      {error && <img className="live-video-still" src={lastFrameSrcRef.current || undefined} alt={t("extractedFrameAlt")} />}
      <canvas ref={canvasRef} className={`live-video-canvas ${error ? "has-error" : ""}`} aria-label={t("liveCanvasAlt")} />
      <span className="live-preview-fps">{t("previewFps").replace("{fps}", String(measuredFps))}</span>
      {rendererNotice && <div className="live-video-overlay-error render-fallback" role="status">{rendererNotice}</div>}
      {error && <div className="live-video-overlay-error render-fallback" role="status">{error}</div>}
      <div className="live-video-controls">
        <button onClick={() => void (playing ? pause() : play())} aria-label={playing ? t("pause") : t("play")}>{playing ? <Pause size={16} /> : <Play size={16} />}</button>
        <span>{formatTime(time)}</span>
        <input type="range" min={0} max={duration || 0} step={0.1} value={Math.min(time, duration || 0)} aria-label={t("seekVideo")} onChange={(event) => { void pause(); positionRef.current = Number(event.target.value); setTime(positionRef.current); }} />
        <span>{formatTime(duration)}</span>
        <button onClick={() => void toggleFullscreen()} aria-label={t("fullscreen")}><Maximize2 size={15} /></button>
      </div>
    </div>
  );
}
