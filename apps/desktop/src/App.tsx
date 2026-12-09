import { useCallback, useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  Activity, AlertCircle, ArrowDownToLine, Check, ChevronRight,
  CircleHelp, Cpu, FileImage, FileVideo, FolderOpen, Gauge, Image as ImageIcon,
  Info, Layers3, LoaderCircle, Maximize2, MonitorCog, Pause, Play, Plus, Settings2,
  ShieldCheck, Sparkles, WandSparkles, X,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { parseYouTubeVideoId } from "./youtube";
import { LiveVideoPlayer } from "./LiveVideoPlayer";
import { FfmpegLivePreview } from "./FfmpegLivePreview";
import { translate, type Locale } from "./i18n";

type SystemStatus = {
  gpu: null | {
    name: string; backend: string; deviceType: string; driver: string;
    driverInfo: string; vendor: number; vramMb: number; vramSource: string; fp16: boolean;
  };
  cpuThreads: number;
  ffmpeg: string | null;
  ffprobe: string | null;
};

type ImageInfo = { name: string; width: number; height: number; sizeBytes: number; previewUrl: string };
type VideoInfo = {
  name: string; width: number; height: number; fps: number; durationSecs: number;
  codec: string; pixelFormat: string; colorTransfer: string; bitDepth: number; isHdr: boolean;
  bitrateKbps: number; hasAudio: boolean; playbackPath: string | null; previewUrl: string;
};
type ProcessReport = {
  id: string; previewUrl: string; sourceWidth: number; sourceHeight: number;
  outputWidth: number; outputHeight: number; contentKind: string; algorithms: string[];
  backend: string; elapsedMs: number;
};
type VideoProcessReport = ProcessReport & {
  frames: number; outputFrames: number; interpolatedFrames: number; sceneCutFallbackFrames: number;
  profileTransitions: number; profileAdjustments: number;
  frameGenerationEnabled: boolean; fps: number; processingFps: number; outputPath: string;
};
type VideoProgress = {
  requestId: string; phase: "preparing" | "timestamps" | "processing";
  frames: number; estimatedFrames: number; elapsedSecs: number;
  processingFps: number; estimatedRemainingSecs: number;
};
type Selection =
  | { kind: "image"; path: string; data: ImageInfo }
  | { kind: "video"; path: string; data: VideoInfo };
type HistoryEntry =
  | { kind: "image"; report: ProcessReport; selection: Extract<Selection, { kind: "image" }> }
  | { kind: "video"; report: VideoProcessReport; selection: Extract<Selection, { kind: "video" }> };
type Page = "home" | "jobs" | "settings" | "about";
type SourceMode = "image" | "video" | "link";

const IMAGE_EXTS = ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"];
const VIDEO_EXTS = ["mp4", "mkv", "webm", "mov", "avi", "m4v"];

function extension(path: string) {
  return path.split(/[.\\/]/).pop()?.toLowerCase() ?? "";
}
function humanBytes(bytes: number) {
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
function duration(seconds: number) {
  if (!Number.isFinite(seconds) || seconds <= 0) return "Süre okunamadı";
  const total = Math.floor(seconds);
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}
function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function NavItem({ icon: Icon, label, active, onClick }: {
  icon: LucideIcon; label: string; active: boolean; onClick: () => void;
}) {
  return (
    <button className={`nav-item ${active ? "active" : ""}`} onClick={onClick} aria-current={active ? "page" : undefined}>
      <Icon size={20} strokeWidth={1.8} /><span>{label}</span>
    </button>
  );
}

export default function App() {
  const [locale, setLocale] = useState<Locale>(() => {
    try {
      const saved = localStorage.getItem("104vision.locale");
      return saved === "en" || saved === "az" ? saved : "tr";
    } catch {
      return "tr";
    }
  });
  const t = (key: Parameters<typeof translate>[1]) => translate(locale, key);
  const [page, setPage] = useState<Page>("home");
  const [mode, setMode] = useState<SourceMode>("image");
  const [selection, setSelection] = useState<Selection | null>(null);
  const [report, setReport] = useState<ProcessReport | null>(null);
  const [videoReport, setVideoReport] = useState<VideoProcessReport | null>(null);
  const [frameGenerationEnabled, setFrameGenerationEnabled] = useState(false);
  const [videoWorkflowMode, setVideoWorkflowMode] = useState<"live" | "render">("live");
  const [videoPlaybackMode, setVideoPlaybackMode] = useState<"source" | "live" | "enhanced">("source");
  const [autoPlayLivePreview, setAutoPlayLivePreview] = useState(false);
  const [videoPlaybackError, setVideoPlaybackError] = useState("");
  const [useFfmpegLivePreview, setUseFfmpegLivePreview] = useState(false);
  const [videoProgress, setVideoProgress] = useState<VideoProgress>({ requestId: "", phase: "preparing", frames: 0, estimatedFrames: 0, elapsedSecs: 0, processingFps: 0, estimatedRemainingSecs: 0 });
  const [videoStartedAt, setVideoStartedAt] = useState<number | null>(null);
  const [clockNow, setClockNow] = useState(() => Date.now());
  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [statusError, setStatusError] = useState("");
  const [busy, setBusy] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [split, setSplit] = useState(50);
  const [link, setLink] = useState("");
  const [linkMessage, setLinkMessage] = useState("");
  const [youtubeVideoId, setYoutubeVideoId] = useState<string | null>(null);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [requestId, setRequestId] = useState("");
  const browserInput = useRef<HTMLInputElement>(null);
  const videoElement = useRef<HTMLVideoElement>(null);
  const videoPlaybackCard = useRef<HTMLDivElement>(null);

  useEffect(() => {
    document.documentElement.lang = locale;
    try { localStorage.setItem("104vision.locale", locale); } catch { /* local storage may be disabled */ }
  }, [locale]);

  useEffect(() => {
    if (!busy || videoStartedAt === null) return;
    const timer = window.setInterval(() => setClockNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [busy, videoStartedAt]);

  const refreshStatus = useCallback(async () => {
    if (!isTauri()) {
      setStatusError("Donanım bilgisi için masaüstü uygulaması gerekli.");
      return;
    }
    try {
      const value = await invoke<SystemStatus>("system_status");
      setStatus(value);
      setStatusError("");
    } catch (reason) {
      setStatusError(errorText(reason));
    }
  }, []);

  const acceptPath = useCallback(async (path: string, explicitMode?: SourceMode) => {
    setError("");
    setNotice("");
    setReport(null);
    setVideoReport(null);
    setFrameGenerationEnabled(false);
    setVideoPlaybackMode("source");
    setAutoPlayLivePreview(false);
    setVideoPlaybackError("");
    setUseFfmpegLivePreview(false);
    const ext = extension(path);
    const selectedMode = explicitMode ?? (VIDEO_EXTS.includes(ext) ? "video" : "image");
    try {
      if (selectedMode === "image" && IMAGE_EXTS.includes(ext)) {
        const data = await invoke<ImageInfo>("inspect_image", { path });
        setSelection({ kind: "image", path, data });
        setMode("image");
      } else if (selectedMode === "video" && VIDEO_EXTS.includes(ext)) {
        const data = await invoke<VideoInfo>("inspect_video", { path });
        setSelection({ kind: "video", path, data });
        setVideoWorkflowMode("live");
        setMode("video");
      } else {
        throw new Error("Bu dosya biçimi desteklenmiyor.");
      }
      setPage("home");
    } catch (reason) {
      setError(errorText(reason));
      setSelection(null);
    }
  }, []);

  useEffect(() => {
    void refreshStatus();
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    void getCurrentWindow().onDragDropEvent((event) => {
      if (event.payload.type === "drop" && event.payload.paths.length > 0) {
        void acceptPath(event.payload.paths[0]);
      }
    }).then((off) => { unlisten = off; });
    return () => unlisten?.();
  }, [acceptPath, refreshStatus]);

  useEffect(() => {
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    void listen<VideoProgress>("video-progress", (event) => {
      if (event.payload.requestId === requestId) setVideoProgress(event.payload);
    }).then((off) => { unlisten = off; });
    return () => unlisten?.();
  }, [requestId]);

  const chooseFile = async (kind: "image" | "video") => {
    setError("");
    if (!isTauri()) {
      browserInput.current?.click();
      return;
    }
    try {
      const chosen = await open({
        multiple: false,
        title: kind === "image" ? "Görsel seç" : "Video seç",
        filters: [{ name: kind === "image" ? "Görseller" : "Videolar", extensions: kind === "image" ? IMAGE_EXTS : VIDEO_EXTS }],
      });
      if (typeof chosen === "string") await acceptPath(chosen, kind);
    } catch (reason) {
      setError(errorText(reason));
    }
  };

  const process = async () => {
    const sourceSelection = selection;
    if (sourceSelection?.kind !== "image" || !isTauri()) {
      if (!isTauri()) setError("Görsel işleme masaüstü uygulamasında çalışır.");
      return;
    }
    const id = crypto.randomUUID();
    setRequestId(id);
    setBusy(true);
    setCancelling(false);
    setError("");
    setNotice("");
    setReport(null);
    setVideoReport(null);
    try {
      const result = await invoke<ProcessReport>("process_image", { requestId: id, path: sourceSelection.path });
      setReport(result);
      setHistory((items) => [{ kind: "image", report: result, selection: sourceSelection }, ...items]);
      setNotice("Görsel işlendi. Sonucu karşılaştırabilir veya PNG olarak dışa aktarabilirsin.");
      setSplit(50);
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
      setCancelling(false);
      setRequestId("");
    }
  };

  const processVideo = async () => {
    const sourceSelection = selection;
    if (sourceSelection?.kind !== "video" || !isTauri()) {
      if (!isTauri()) setError("Video işleme masaüstü uygulamasında çalışır.");
      return;
    }
    const id = crypto.randomUUID();
    setRequestId(id); setBusy(true); setCancelling(false); setError(""); setNotice("");
    setVideoStartedAt(Date.now());
    setReport(null); setVideoReport(null); setVideoPlaybackMode("source"); setAutoPlayLivePreview(false); setVideoPlaybackError(""); setUseFfmpegLivePreview(false); setVideoProgress({ requestId: id, phase: "preparing", frames: 0, estimatedFrames: 0, elapsedSecs: 0, processingFps: 0, estimatedRemainingSecs: 0 });
    try {
      const result = await invoke<VideoProcessReport>("process_video", { requestId: id, path: sourceSelection.path, frameGeneration: frameGenerationEnabled, targetHeight: 2160 });
      setVideoReport(result);
      setHistory((items) => [{ kind: "video", report: result, selection: sourceSelection }, ...items]);
      setNotice(result.frameGenerationEnabled
        ? `Video işlendi: ${result.frames} kaynak kare, ${result.interpolatedFrames} ara kare ve ${result.sceneCutFallbackFrames} sahne-kesmesi yedeği; çıktı ${result.fps.toFixed(2)} FPS.`
        : `Video işlendi: ${result.frames} kaynak kare; gerçek işleme hızı ${result.processingFps.toFixed(2)} FPS.`);
      setSplit(50);
    } catch (reason) { setError(errorText(reason)); }
    finally { setBusy(false); setCancelling(false); setRequestId(""); setVideoStartedAt(null); }
  };

  const cancel = async () => {
    if (!requestId) return;
    setCancelling(true);
    try {
      await invoke<boolean>("cancel_process", { requestId });
    } catch (reason) {
      setError(errorText(reason));
    }
  };

  const exportResult = async () => {
    if (!report || !isTauri()) return;
    try {
      const destination = await save({
        title: "İyileştirilmiş görseli kaydet",
        defaultPath: "104vision-sonuc.png",
        filters: [{ name: "PNG görsel", extensions: ["png"] }],
      });
      if (!destination) return;
      await invoke("export_image", { resultId: report.id, destination });
      setNotice("PNG dosyası seçtiğin klasöre kaydedildi.");
      setError("");
    } catch (reason) {
      setError(errorText(reason));
    }
  };

  const exportVideo = async () => {
    if (!videoReport || !isTauri()) return;
    try {
      const destination = await save({ title: "İyileştirilmiş videoyu kaydet", defaultPath: "104vision-sonuc.mkv", filters: [{ name: "Matroska video", extensions: ["mkv"] }] });
      if (!destination) return;
      await invoke("export_video", { resultId: videoReport.id, destination });
      setNotice("MKV video seçtiğin klasöre kaydedildi."); setError("");
    } catch (reason) { setError(errorText(reason)); }
  };

  const toggleVideoPlayback = (next: "source" | "live" | "enhanced") => {
    videoElement.current?.pause();
    setVideoPlaybackError("");
    setUseFfmpegLivePreview(false);
    setAutoPlayLivePreview(next === "live");
    setVideoPlaybackMode(next);
    if (next === "live") {
      window.requestAnimationFrame(() => videoPlaybackCard.current?.scrollIntoView({ behavior: "smooth", block: "center" }));
    }
  };

  const useFfmpegPlaybackFallback = (resumePlayback: boolean) => {
    setVideoPlaybackError(t("ffmpegFallbackNotice"));
    setUseFfmpegLivePreview(true);
    setAutoPlayLivePreview(resumePlayback);
  };

  const useSourcePlaybackFallback = () => {
    useFfmpegPlaybackFallback(autoPlayLivePreview);
  };

  const fullscreenVideo = async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else if (videoElement.current) await videoElement.current.requestFullscreen();
    } catch (reason) {
      setVideoPlaybackError(`Tam ekran açılamadı: ${errorText(reason)}`);
    }
  };

  const resetSelection = () => {
    setSelection(null);
    setReport(null);
    setVideoReport(null);
    setVideoPlaybackMode("source");
    setAutoPlayLivePreview(false);
    setVideoPlaybackError("");
    setUseFfmpegLivePreview(false);
    setError("");
    setNotice("");
  };

  const handleBrowserFile = async (file?: File) => {
    if (!file) return;
    setError("Tarayıcı önizlemesi yalnızca arayüzü gösterir. Gerçek işleme için masaüstü uygulamasını aç.");
  };

  const activeImage = selection?.kind === "image" ? selection.data : null;
  const activeVideo = selection?.kind === "video" ? selection.data : null;
  const visibleReport = mode === "video" ? videoReport : report;
  const rawVideoPlaybackPath = videoPlaybackMode === "enhanced" ? videoReport?.outputPath : activeVideo?.playbackPath;
  const videoPlaybackPath = rawVideoPlaybackPath ?? undefined;
  const videoElapsedSecs = videoStartedAt === null
    ? videoProgress.elapsedSecs
    : Math.max(0, (clockNow - videoStartedAt) / 1000);

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand-tile"><img src="/104vision-mark.png" alt="" /><span>104<span className="brand-v">V</span>ision</span></div>
        <nav className="main-nav" aria-label={t("navigation")}>
          <NavItem icon={Layers3} label={t("home")} active={page === "home"} onClick={() => setPage("home")} />
          <NavItem icon={Activity} label={t("jobs")} active={page === "jobs"} onClick={() => setPage("jobs")} />
          <NavItem icon={Settings2} label={t("settings")} active={page === "settings"} onClick={() => setPage("settings")} />
          <NavItem icon={CircleHelp} label={t("about")} active={page === "about"} onClick={() => setPage("about")} />
        </nav>
        <div className="sidebar-spacer" />
        <div className={`hardware-tile ${status?.gpu ? "hardware-ready" : ""}`}>
          <div className="hardware-icon"><MonitorCog size={22} /></div>
          <div className="hardware-copy">
            <strong>{status?.gpu?.name ?? (status ? "GPU bulunamadı" : "Donanım denetleniyor")}</strong>
            <span className="hardware-state"><i />{status?.gpu ? `${status.gpu.backend} hazır` : status ? "CPU modu kullanılabilir" : statusError || "Bağlanıyor"}</span>
            {status?.gpu && status.gpu.vramMb > 0 && status.gpu.vramSource !== "estimate" && (
              <small>{(status.gpu.vramMb / 1024).toFixed(1)} GB · {status.gpu.vramSource}</small>
            )}
          </div>
          {status?.gpu && <button className="icon-button hardware-refresh" title="Donanımı yeniden tara" onClick={() => void refreshStatus()}><Gauge size={15} /></button>}
        </div>
        <div className="sidebar-foot">Yerel işlem · Dosyaların cihazında kalır</div>
      </aside>

      <main className="main-area">
        <header className="topbar">
          <div className="topbar-title">
            <p className="eyebrow">{t("workspace")}</p>
            <h1>{page === "home" ? t("improveMedia") : page === "jobs" ? t("jobs") : page === "settings" ? t("settings") : `104Vision · ${t("about")}`}</h1>
          </div>
          <div className="topbar-actions">
            <span className="local-pill"><ShieldCheck size={14} />{mode === "link" && youtubeVideoId ? t("youtubeConnects") : t("localPrivate")}</span>
            <div className="avatar-mark">104</div>
          </div>
        </header>

        {page === "home" && (
          <section className="workspace">
            <div className="intro-row">
              <div>
                <p className="intro-copy">{mode === "video" ? t("videoIntro") : "Görselini işle, sonucu karşılaştır ve istediğinde kaydet."}</p>
                <p className="intro-note">{mode === "video" ? t("videoModes") : "PNG dışa aktarma"}</p>
              </div>
              <div className="engine-tag"><span className={`engine-dot ${status?.gpu ? "ready" : status ? "fallback" : ""}`} />{status?.gpu ? "GPU hazır" : status ? "CPU yedek yolu hazır" : "Arka uç denetleniyor"}</div>
            </div>

            <div className="work-grid">
              <section className="control-panel" aria-label="Medya seçimi ve işleme">
                <div className="source-tabs" role="tablist" aria-label={t("navigation")}>
                  <button role="tab" aria-selected={mode === "image"} className={mode === "image" ? "selected" : ""} onClick={() => { setMode("image"); setVideoReport(null); if (selection?.kind !== "image") { setSelection(null); setReport(null); } setError(""); }}><ImageIcon size={17} /> {t("photo")}</button>
                  <button role="tab" aria-selected={mode === "video"} className={mode === "video" ? "selected" : ""} onClick={() => { setMode("video"); setReport(null); if (selection?.kind !== "video") { setSelection(null); setVideoReport(null); } setError(""); }}><Play size={17} /> {t("video")}</button>
                  <button role="tab" aria-selected={mode === "link"} className={mode === "link" ? "selected" : ""} onClick={() => { setMode("link"); setError(""); }}><Plus size={17} /> {t("youtube")}</button>
                </div>

                {mode !== "link" ? (
                  <div className={`drop-zone ${selection ? "has-file" : ""}`} onDragOver={(event) => event.preventDefault()}>
                    {selection ? (
                      <>
                        <div className="file-badge">{selection.kind === "image" ? <FileImage size={22} /> : <FileVideo size={22} />}</div>
                        <div className="selected-file">
                          <strong title={selection.data.name}>{selection.data.name}</strong>
                          <span>{selection.data.width} × {selection.data.height} px · {selection.kind === "image" ? humanBytes(selection.data.sizeBytes) : duration(selection.data.durationSecs)}</span>
                        </div>
                        <button className="icon-button remove-file" aria-label="Dosyayı kaldır" onClick={resetSelection}><X size={17} /></button>
                      </>
                    ) : (
                      <>
                        <div className="upload-symbol"><FolderOpen size={25} /></div>
                        <strong>{mode === "image" ? t("addPhoto") : t("addVideo")}</strong>
                        <span>{t("chooseFromDevice")}</span>
                        <button className="subtle-button" onClick={() => void chooseFile(mode)}><FolderOpen size={16} /> {t("chooseFile")}</button>
                        <small>{mode === "image" ? "PNG · JPG · WebP · BMP · TIFF · en fazla 20 MP" : "MP4 · MKV · WebM · MOV · AVI"}</small>
                      </>
                    )}
                  </div>
                ) : (
                  <form className="link-panel" onSubmit={(event) => {
                    event.preventDefault();
                    const videoId = parseYouTubeVideoId(link);
                    setYoutubeVideoId(videoId);
                    setLinkMessage(videoId
                      ? "Video bağlantısı tanındı. Önizleme YouTube’un resmi oynatıcısında açılıyor; bu, videonun oynatılabileceği veya 104Vision ile işlenebileceği anlamına gelmez."
                      : "Geçerli bir HTTPS YouTube video bağlantısı gir. YouTube, youtu.be, shorts, live ve embed biçimleri desteklenir.");
                  }}>
                    <label htmlFor="media-link">YouTube video URL</label>
                    <div className="link-input-row"><input id="media-link" type="url" value={link} onChange={(event) => { setLink(event.target.value); setYoutubeVideoId(null); setLinkMessage(""); }} placeholder="https://www.youtube.com/watch?v=…" autoComplete="off" /><button className="subtle-button" type="submit">Kontrol et</button></div>
                    <p>Yalnızca YouTube’un resmi gömme oynatıcısı kullanılır. Oynatıcı açıldığında YouTube’a ağ bağlantısı kurulur; video indirilmez ve 104Vision tarafından işlenmez. Oynatma, YouTube’un bölge, yaş ve gömme izinlerine bağlıdır.</p>
                    {linkMessage && <div className={`inline-message ${youtubeVideoId ? "link-valid" : ""}`} role="status"><Info size={15} />{linkMessage}</div>}
                  </form>
                )}
                <input ref={browserInput} className="visually-hidden" type="file" accept={mode === "video" ? VIDEO_EXTS.map((ext) => `.${ext}`).join(",") : IMAGE_EXTS.map((ext) => `.${ext}`).join(",")} onChange={(event) => void handleBrowserFile(event.target.files?.[0])} />

                {mode !== "link" && (
                  <div className="auto-card">
                    <div className="auto-icon"><WandSparkles size={20} /></div>
                    <div><strong>{t("autoAnalysis")}</strong><span>{t("autoAnalysisDescription")}</span></div>
                    <span className="auto-state"><Check size={14} /> {t("enabled")}</span>
                  </div>
                )}

                {mode === "image" && (
                  <div className="action-area">
                    {busy ? (
                      <div className="busy-actions"><div className="busy-label"><LoaderCircle size={18} className="spin" />{cancelling ? "İptal ediliyor…" : "Görsel işleniyor"}</div><button className="cancel-button" onClick={() => void cancel()} disabled={cancelling}><Pause size={15} /> İptal et</button></div>
                    ) : (
                      <button className="primary-button" disabled={!activeImage} onClick={() => void process()}><Sparkles size={20} /> {t("improvePhoto")}</button>
                    )}
                    <p>2160 px yükseklik hedefi · en-boy oranı korunur · en fazla 20 MP. Kaynak dosyan korunur.</p>
                  </div>
                )}
                {mode === "video" && activeVideo && (
                  <div className="action-area">
                    <div className="video-mode-switch" role="group" aria-label={t("videoMode")}>
                      <button className={videoWorkflowMode === "live" ? "active" : ""} onClick={() => { setVideoWorkflowMode("live"); setVideoPlaybackMode("source"); }} disabled={busy || !activeVideo.playbackPath || activeVideo.isHdr}>{t("livePreview")}</button>
                      <button className={videoWorkflowMode === "render" ? "active" : ""} onClick={() => { setVideoWorkflowMode("render"); setVideoPlaybackMode("source"); }} disabled={busy}>{t("render")}</button>
                    </div>
                    {videoWorkflowMode === "live" ? (
                      <>
                        <div className="video-readonly"><Info size={16} /><span>{t("liveDescription")}</span></div>
                        {!activeVideo.playbackPath && <div className="video-readonly"><Info size={16} /><span>{t("localPlaybackUnavailable")}</span></div>}
                        {activeVideo.isHdr && <div className="video-readonly"><Info size={16} /><span>{t("hdrLiveUnavailable")}</span></div>}
                        {activeVideo.playbackPath && !activeVideo.isHdr && <button className="primary-button" onClick={() => toggleVideoPlayback("live")}><Play size={18} /> {t("openLivePreview")}</button>}
                      </>
                    ) : (
                      <>
                    <div className="video-readonly"><Info size={16} /><span>{t("fullRenderDescription")}</span></div>
                    <label className="experimental-option">
                      <input
                        type="checkbox"
                        checked={frameGenerationEnabled}
                        onChange={(event) => setFrameGenerationEnabled(event.target.checked)}
                        disabled={busy || activeVideo.isHdr || activeVideo.fps <= 0 || activeVideo.fps > 120}
                      />
                      <span><strong>{t("frameGeneration")} · {t("experimental")}</strong><small>{t("frameGenerationDescription")}</small></span>
                    </label>
                    {activeVideo.fps > 120 && <div className="video-readonly"><Info size={16} /><span>{t("frameGenerationFpsLimit")}</span></div>}
                    {activeVideo.fps <= 0 && <div className="video-readonly"><Info size={16} /><span>{t("sourceFpsUnknown")}</span></div>}
                    {busy ? <div className="busy-actions"><div className="busy-label"><LoaderCircle size={18} className="spin" /><span>{cancelling ? t("canceling") : videoProgress.phase === "preparing" ? <>{t("videoPreparing")} · {duration(videoElapsedSecs)} {t("elapsed")}</> : videoProgress.phase === "timestamps" ? <>{t("timestampsScanning")} · {duration(videoElapsedSecs)} {t("elapsed")} · {t("remaining")}</> : <>{t("videoProcessing")} · {videoProgress.frames}{videoProgress.estimatedFrames ? ` / ~${videoProgress.estimatedFrames}` : ""} kare · {videoProgress.processingFps.toFixed(1)} {t("processingFps")} · {duration(videoElapsedSecs)} {t("elapsed")} · ~{duration(videoProgress.estimatedRemainingSecs)} {t("remaining")}</>}</span></div><button className="cancel-button" onClick={() => void cancel()} disabled={cancelling}><Pause size={15} /> {t("cancel")}</button></div> : <button className="primary-button" disabled={!activeVideo || activeVideo.isHdr} onClick={() => void processVideo()}><Sparkles size={20} /> {activeVideo.isHdr ? t("hdrRequired") : t("startRenderAction")}</button>}
                    {activeVideo.isHdr && <div className="video-readonly"><Info size={16} /><span>{t("hdrBlocked").replace("{transfer}", activeVideo.colorTransfer).replace("{bits}", String(activeVideo.bitDepth))}</span></div>}
                    {!activeVideo.playbackPath && <div className="video-readonly"><Info size={16} /><span>{t("platformPlaybackUnavailable")}</span></div>}
                    <p>{t("timestampCopy")}</p>
                      </>
                    )}
                  </div>
                )}
                {mode === "video" && !activeVideo && (
                  <div className="video-readonly"><Info size={16} /><span>{t("selectVideoToRender")}</span></div>
                )}
                {error && <div className="alert error-alert" role="alert"><AlertCircle size={17} /><span>{error}</span></div>}
                {notice && <div className="alert success-alert" role="status"><Check size={17} /><span>{notice}</span></div>}
              </section>

              <section className="preview-panel" aria-label="Gerçek medya önizlemesi">
                {mode === "link" && youtubeVideoId ? (
                  <>
                    <div className="youtube-player-frame">
                      <iframe
                        title="YouTube resmi video oynatıcısı"
                        src={`https://www.youtube.com/embed/${youtubeVideoId}?playsinline=1`}
                        referrerPolicy="strict-origin-when-cross-origin"
                        allow="encrypted-media; picture-in-picture; fullscreen"
                        allowFullScreen
                      />
                    </div>
                    <div className="preview-caption"><span className="caption-icon"><Play size={16} /></span><div><strong>YouTube resmi oynatıcı</strong><span>Video YouTube tarafından sunulur. Bu önizleme 104Vision kare işleme veya yükseltmesi yapmaz.</span></div></div>
                  </>
                ) : (activeImage || activeVideo) && mode !== "link" ? (
                  <>
                    <div className="preview-stage">
                      <img className="preview-base" src={activeImage?.previewUrl ?? activeVideo?.previewUrl} alt={activeImage ? "Seçilen görselin gerçek önizlemesi" : "Videodan çıkarılan ilk kare"} />
                      {visibleReport && (
                        <img className="preview-result" src={visibleReport.previewUrl} alt="104Vision işleminden gerçek sonuç" style={{ clipPath: `inset(0 0 0 ${split}%)` }} />
                      )}
                      {visibleReport ? (
                        <>
                          <span className="image-label label-before">Önce <small>{visibleReport.sourceWidth} × {visibleReport.sourceHeight}</small></span>
                          <span className="image-label label-after">Sonra <small>{visibleReport.outputWidth} × {visibleReport.outputHeight}</small></span>
                          <div className="comparison-line" style={{ left: `${split}%` }}><span><ChevronRight size={13} /><ChevronRight size={13} className="flip-icon" /></span></div>
                          <input className="comparison-range" type="range" min="3" max="97" value={split} onChange={(event) => setSplit(Number(event.target.value))} aria-label="Önce ve sonra karşılaştırma çizgisi" />
                        </>
                      ) : (
                        <span className="image-label label-before">{activeVideo ? "Videodan kare" : "Orijinal"}<small>{activeImage ? `${activeImage.width} × ${activeImage.height}` : `${activeVideo?.width} × ${activeVideo?.height}`}</small></span>
                      )}
                      {busy && <div className="processing-overlay"><LoaderCircle size={22} className="spin" />Gerçek sonuç hazırlanıyor</div>}
                    </div>
                    {visibleReport ? (
                      <div className="result-strip">
                        <div className="result-heading"><div><strong>İşlem tamamlandı</strong><span>{visibleReport.algorithms.join(" + ")} · {visibleReport.backend}</span></div><button className="export-button" onClick={() => mode === "video" ? void exportVideo() : void exportResult()}><ArrowDownToLine size={16} /> {mode === "video" ? "MKV olarak kaydet" : "PNG olarak kaydet"}</button></div>
                        <div className="result-metrics"><span><Sparkles size={14} /> {visibleReport.contentKind} profili</span><span><Gauge size={14} /> {visibleReport.elapsedMs.toFixed(0)} ms</span>{videoReport && <><span><Play size={14} /> {videoReport.frames} kaynak → {videoReport.outputFrames} çıktı karesi · {videoReport.frameGenerationEnabled ? `${videoReport.fps.toFixed(2)} çıktı FPS` : `${videoReport.fps.toFixed(2)} ortalama FPS`}</span>{videoReport.frameGenerationEnabled && <span><Activity size={14} /> {videoReport.interpolatedFrames} hareket ara karesi · {videoReport.sceneCutFallbackFrames} kesme yedeği</span>}{videoReport.profileTransitions > 0 && <span><Layers3 size={14} /> {videoReport.profileTransitions} kararlı sahne profili geçişi</span>}{videoReport.profileAdjustments > 0 && <span><Layers3 size={14} /> {videoReport.profileAdjustments} gürültü profili güncellemesi</span>}<span><Gauge size={14} /> Gerçek işleme {videoReport.processingFps.toFixed(2)} FPS</span></>}</div>
                      </div>
                    ) : activeVideo ? (
                      <>
                      {activeVideo.isHdr && <div className="video-readonly"><Info size={16} /><span>HDR kaynağın bu önizlemesi 8 bit RGB olarak gösterilir; renk doğruluğu garanti edilmez. İşleme güvenli HDR renk yönetimi gelene kadar kapalıdır.</span></div>}
                      <div className="video-meta-grid">
                        <span><small>{t("resolution")}</small><strong>{activeVideo.width} × {activeVideo.height}</strong></span>
                        <span><small>{t("frameRate")}</small><strong>{activeVideo.fps > 0 ? `${activeVideo.fps.toFixed(2)} FPS` : t("unknown")}</strong></span>
                        <span><small>{t("codec")}</small><strong>{activeVideo.codec}</strong></span>
                        <span><small>{t("colorBitDepth")}</small><strong>{activeVideo.colorTransfer} · {activeVideo.bitDepth} bit{activeVideo.isHdr ? " · HDR" : ""}</strong></span>
                        <span><small>{t("durationAudio")}</small><strong>{duration(activeVideo.durationSecs)} · {activeVideo.hasAudio ? t("audioAvailable") : t("audioUnavailable")}</strong></span>
                      </div>
                      </>
                    ) : (
                      <div className="preview-caption"><span className="caption-icon"><ImageIcon size={16} /></span><div><strong>Kaynağın hazır</strong><span>İşlemden sonra kaydırıcı gerçek önce/sonra görüntülerini karşılaştırır.</span></div></div>
                    )}
                    {activeVideo?.playbackPath && (
                      <div className="video-player-card" ref={videoPlaybackCard}>
                        <div className="video-player-heading">
                          <strong>{t("videoPlayback")}</strong>
                          <div className="video-player-actions">
                            <button className={videoPlaybackMode === "source" ? "active" : ""} onClick={() => toggleVideoPlayback("source")}>{t("source")}</button>
                            <button className={videoPlaybackMode === "live" ? "active" : ""} onClick={() => toggleVideoPlayback("live")}>{t("live")}</button>
                            <button className={videoPlaybackMode === "enhanced" ? "active" : ""} disabled={!videoReport} onClick={() => toggleVideoPlayback("enhanced")}>{t("enhanced")}</button>
                            {videoPlaybackMode !== "live" && <button className="video-fullscreen" title="Tam ekran" aria-label="Videoyu tam ekrana al" onClick={() => void fullscreenVideo()}><Maximize2 size={15} /></button>}
                          </div>
                        </div>
                        {useFfmpegLivePreview && videoPlaybackPath ? (
                          <FfmpegLivePreview key={`ffmpeg:${videoPlaybackPath}`} path={videoPlaybackPath} width={activeVideo.width} height={activeVideo.height} duration={activeVideo.durationSecs} autoPlay={autoPlayLivePreview} t={t} />
                        ) : videoPlaybackMode === "live" && videoPlaybackPath ? (
                          <LiveVideoPlayer key={videoPlaybackPath} src={convertFileSrc(videoPlaybackPath)} width={activeVideo.width} height={activeVideo.height} autoPlay={autoPlayLivePreview} onSourceError={useFfmpegPlaybackFallback} t={t} />
                        ) : (
                          <video ref={videoElement} key={videoPlaybackMode + ":" + (videoPlaybackPath ?? "")} className="video-player" src={videoPlaybackPath ? convertFileSrc(videoPlaybackPath) : undefined} controls playsInline preload="metadata" onError={useSourcePlaybackFallback} />
                        )}
                        {videoPlaybackError && <div className="video-playback-error" role="status">{videoPlaybackError}</div>}
                        <small>{t("ffmpegFallbackDetail")}</small>
                      </div>
                    )}
                  </>
                ) : (
                  <div className="empty-preview">
                    <div className="empty-orbit"><div className="empty-square"><ImageIcon size={34} strokeWidth={1.4} /></div><Sparkles className="orbit-spark" size={18} /></div>
                    <strong>{mode === "link" ? "YouTube önizlemesi burada görünür" : "Karşılaştırma burada görünür"}</strong>
                    <span>{mode === "link" ? "Bir HTTPS YouTube video bağlantısı girip kontrol et. Örnek içerik yüklenmez." : "Önce bir görsel seç. Örnek görsel kullanılmıyor."}</span>
                    {mode !== "link" && <button className="empty-pick" onClick={() => void chooseFile(mode === "video" ? "video" : "image")}><Plus size={16} /> Medya ekle</button>}
                  </div>
                )}
              </section>
            </div>

          </section>
        )}

        {page === "jobs" && <JobsPage history={history} onOpen={(item) => {
          setSelection(item.selection);
          setMode(item.kind);
          setReport(item.kind === "image" ? item.report : null);
          setVideoReport(item.kind === "video" ? item.report : null);
          setVideoPlaybackMode("source");
          setVideoPlaybackError("");
          setSplit(50);
          setPage("home");
          setNotice("");
          setError("");
        }} />}
        {page === "settings" && <SettingsPage status={status} statusError={statusError} onRefresh={() => void refreshStatus()} locale={locale} onLocaleChange={setLocale} t={t} />}
        {page === "about" && <AboutPage />}
      </main>
    </div>
  );
}

function JobsPage({ history, onOpen }: { history: HistoryEntry[]; onOpen: (item: HistoryEntry) => void }) {
  return (
    <section className="secondary-page">
      <div className="page-intro"><div className="page-icon"><Activity /></div><div><h2>Bu oturumdaki işler</h2><p>Tamamlanan görsel ve video işlemlerini yeniden açıp karşılaştırabilir veya kaydedebilirsin.</p></div></div>
      {history.length === 0 ? <div className="empty-list"><Layers3 size={24} /><strong>Henüz tamamlanan işlem yok</strong><span>Bir görsel veya video seçip işlediğinde sonucu burada görebilirsin.</span></div> : (
        <div className="job-list">{history.map((item) => <button className="job-row" key={item.report.id} onClick={() => onOpen(item)}><span className="job-check">{item.kind === "video" ? <FileVideo size={16} /> : <FileImage size={16} />}</span><div><strong>{item.kind === "video" ? `${item.selection.data.name} · ${item.report.frames} → ${item.report.outputFrames} kare` : `${item.selection.data.name} · ${item.report.sourceWidth} × ${item.report.sourceHeight} → ${item.report.outputWidth} × ${item.report.outputHeight}`}</strong><small>{item.report.algorithms.join(" + ")} · {item.report.backend} · {item.report.contentKind}{item.kind === "video" ? ` · ${item.report.fps.toFixed(2)} ortalama FPS` : ""}</small></div><span className="job-time">{item.report.elapsedMs.toFixed(0)} ms</span><ChevronRight size={17} /></button>)}</div>
      )}
    </section>
  );
}

function SettingsPage({ status, statusError, onRefresh, locale, onLocaleChange, t }: {
  status: SystemStatus | null;
  statusError: string;
  onRefresh: () => void;
  locale: Locale;
  onLocaleChange: (locale: Locale) => void;
  t: (key: Parameters<typeof translate>[1]) => string;
}) {
  return (
    <section className="secondary-page">
      <div className="page-intro"><div className="page-icon"><Settings2 /></div><div><h2>{t("settingsTitle")}</h2><p>{t("settingsDescription")}</p></div></div>
      <div className="settings-list">
        <div className="setting-row"><div className="setting-symbol"><Activity size={19} /></div><div><strong>{t("language")}</strong><span>{t("languageTurkish")} · {t("languageEnglish")} · {t("languageAzerbaijani")}</span></div><select className="locale-setting" value={locale} onChange={(event) => onLocaleChange(event.target.value as Locale)} aria-label={t("language")}><option value="tr">{t("languageTurkish")}</option><option value="en">{t("languageEnglish")}</option><option value="az">{t("languageAzerbaijani")}</option></select></div>
        <div className="setting-row"><div className="setting-symbol"><MonitorCog size={19} /></div><div><strong>{t("graphics")}</strong><span>{status?.gpu ? `${status.gpu.name} · ${status.gpu.backend} · FP16 ${status.gpu.fp16 ? "var" : "yok"}` : statusError || "Taranıyor"}</span></div><button className="subtle-button compact" onClick={onRefresh}>{t("refresh")}</button></div>
        {status?.gpu && <div className="setting-row"><div className="setting-symbol"><Cpu size={19} /></div><div><strong>VRAM</strong><span>{status.gpu.vramMb > 0 && status.gpu.vramSource !== "estimate" ? `${status.gpu.vramMb} MB · ${status.gpu.vramSource}` : "Bu sürücüden güvenilir kapasite alınamadı"}</span></div></div>}
        <div className="setting-row"><div className="setting-symbol"><Cpu size={19} /></div><div><strong>{t("cpuThreads")}</strong><span>{status?.cpuThreads ?? "Masaüstü arka ucu bağlı değil"}</span></div></div>
        <div className="setting-row"><div className="setting-symbol"><FileVideo size={19} /></div><div><strong>{t("videoTools")}</strong><span>FFmpeg: {status?.ffmpeg ?? "bulunamadı"} · FFprobe: {status?.ffprobe ?? "bulunamadı"}</span></div></div>
        <div className="setting-row"><div className="setting-symbol"><Sparkles size={19} /></div><div><strong>{t("outputTarget")}</strong><span>{t("outputDescription")}</span></div></div>
        <div className="setting-row"><div className="setting-symbol"><ShieldCheck size={19} /></div><div><strong>{t("privacy")}</strong><span>{t("privacyDescription")}</span></div></div>
      </div>
    </section>
  );
}

function AboutPage() {
  return (
    <section className="secondary-page about-page">
      <div className="about-brand"><img src="/104vision-mark.png" alt="" /><div><h2>104<span className="brand-v">V</span>ision</h2><p>Beyond Resolution.</p></div></div>
      <div className="about-copy"><h3>Bugün çalışanlar</h3><p>Görseller ve video kareleri için Bicubic, Lanczos3 ve adaptif kenar sınırlamalı yükseltme. GPU yolu desteklenmediğinde CPU yöntemi kullanılır. Yöntemler yapay zekâ modeli değildir.</p><h3>Geliştirme aşamasında</h3><p>Video işleme kaynak kare zamanlarını MKV’nin milisaniye çözünürlüğünde korur ve uyumlu ses/altyazı akışlarını kopyalar. Deneysel CPU ara kare seçeneği yalnızca sabit kare hızlı kaynaklarda çalışır ve üretim kalitesinde FG modeli değildir. YouTube bağlantıları yalnızca resmi oynatıcıda önizlenir; URL medyasını işleme ve öğrenilmiş modeller sonraki aşamalardadır.</p><p className="about-version">Sürüm 0.1.0 · Yerel prototip</p></div>
    </section>
  );
}
