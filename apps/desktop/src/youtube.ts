/** Parse only supported secure YouTube video URLs; this does not test playability. */
export function parseYouTubeVideoId(raw: string): string | null {
  try {
    const url = new URL(raw.trim());
    if (url.protocol !== "https:" || url.username || url.password || url.port) return null;
    const host = url.hostname.toLowerCase();
    if (host === "youtu.be") {
      const parts = url.pathname.split("/").filter(Boolean);
      if (parts.length !== 1) return null;
      return /^[A-Za-z0-9_-]{11}$/.test(parts[0]) ? parts[0] : null;
    }
    if (!["youtube.com", "www.youtube.com", "m.youtube.com"].includes(host)) return null;
    let id: string | null = null;
    if (url.pathname === "/watch") id = url.searchParams.get("v");
    else {
      const parts = url.pathname.split("/").filter(Boolean);
      if (parts.length === 2 && ["embed", "shorts", "live"].includes(parts[0])) id = parts[1];
    }
    return id && /^[A-Za-z0-9_-]{11}$/.test(id) ? id : null;
  } catch {
    return null;
  }
}
