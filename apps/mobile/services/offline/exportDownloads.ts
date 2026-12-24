import { Directory, File, FileMode, Paths } from "expo-file-system";
import { useSyncExternalStore } from "react";
import { Platform } from "react-native";
import {
  entryName,
  internalScopedDirectory,
  isRestrictedTreeUri,
  isSupportedTreeUri,
} from "@/services/offline/downloadDestination";
import { downloadedFileSuffix } from "@/services/offline/fileNaming";
import { currentAuthScope } from "@/stores/auth";
import useOffline, { type OfflineTrack } from "@/stores/offline";

// Android grants Rustio no access to Wavio's private files. Export only the
// current offline store's completed audio, never the parent directory, server
// profile, prefetch cache, or arbitrary paths from restored store records.
const AUDIO = new Set([
  "mp3",
  "mp2",
  "flac",
  "m4a",
  "m4b",
  "mp4",
  "aac",
  "ogg",
  "oga",
  "opus",
  "wav",
  "wma",
  "aiff",
  "aif",
  "alac",
  "webm",
  "mka",
  "ape",
  "wv",
]);
const INDEX = "wavio-offline.json";
const CHUNK = 256 * 1024;

function isDownload(uri: string, scope: string): boolean {
  if (/[?#]/.test(uri)) return false;
  const decoded = decodeURIComponent(uri);
  if (
    !AUDIO.has(entryName(uri).split(".").pop()?.toLowerCase() ?? "") ||
    decoded.includes("\\") ||
    decoded.split("/").some((part) => part === ".." || part === ".")
  )
    return false;
  if (isSupportedTreeUri(uri)) {
    const parts = uri.split("/");
    if (parts.length !== 7 || parts[3] !== "tree" || parts[5] !== "document")
      return false;
    const root = decodeURIComponent(parts[4]).replace(/\/$/, "");
    const path = decodeURIComponent(parts[6]);
    const prefix = root.endsWith(":") ? root : `${root}/`;
    return path.startsWith(`${prefix}${scope}/`);
  }
  const prefix =
    decodeURIComponent(internalScopedDirectory(scope).uri).replace(/\/$/, "") +
    "/";
  return (
    decoded.startsWith(prefix) && !decoded.slice(prefix.length).includes("/")
  );
}

// Server IDs are opaque and can themselves be playback URLs. Only simple IDs
// are eligible for matching after import. A missing ID still permits a local copy.
function publicId(value?: string) {
  if (
    typeof value !== "string" ||
    value.length > 512 ||
    !/^[a-zA-Z0-9_-]+(?:\.[a-zA-Z0-9_-]+)?$/.test(value)
  )
    return;
  if (/token|secret|password|api[-_]?key|bearer/i.test(value)) return;
  return value;
}

function displayText(value?: string) {
  if (typeof value !== "string") return;
  const text = value.trim();
  if (!text || text.length > 1024) return;
  if (
    /(?:https?|file|content|data|ftp|smb):|\/\/|\\|(?:^|\s)[.~]*\/|%2f|%5c|[?&]\w+=|(?:authorization|token|password|secret|api[-_]?key)\s*[:=]|bearer\s+/i.test(
      text,
    )
  )
    return;
  return text;
}

function positive(value?: number) {
  return typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value > 0 &&
    value <= 0xffffffff
    ? value
    : undefined;
}

// Explicit allowlist. In particular do not spread OfflineTrack or its metadata.
function indexEntry(
  track: OfflineTrack,
  file: string,
  fileSuffix: string,
  size: number,
) {
  return {
    file,
    id: publicId(track.id),
    title: displayText(track.title) ?? file,
    artist: displayText(track.artist),
    album: displayText(track.album),
    albumId: publicId(track.albumId),
    duration: positive(Math.round(track.duration)) ?? 0,
    track: positive(track.track),
    year: positive(track.year),
    genre: displayText(track.genre),
    coverArt: publicId(track.coverArt),
    fileSuffix,
    size,
  };
}

// A SAF document must be created by its parent; joining a filename to the URI
// does not work. Expo's copy-to-file with overwrite deletes that document, so
// stream through bounded, async read-only/write-only handles instead.
async function copyFile(source: File, directory: Directory, name: string) {
  const input = source.open(FileMode.ReadOnly);
  let target: File | undefined;
  try {
    const size = input.size;
    if (!size || size < 0 || !Number.isSafeInteger(size))
      throw new Error("Empty download");
    target = directory.createFile(
      name,
      name === INDEX
        ? "application/json"
        : source.type || "application/octet-stream",
    );
    if (entryName(target.uri) !== name) throw new Error("Unexpected filename");
    const output = target.open(FileMode.WriteOnly);
    try {
      let copied = 0;
      while (copied < size) {
        const chunk = await input.readBytes(Math.min(CHUNK, size - copied));
        if (!chunk.byteLength) throw new Error("Incomplete download");
        await output.writeBytes(chunk);
        copied += chunk.byteLength;
      }
      if (output.size !== size) throw new Error("Incomplete copy");
    } finally {
      output.close();
    }
    if (input.size !== size) throw new Error("File size changed");
    return size;
  } catch (error) {
    // Only the document we just created in the new export folder is disposable.
    try {
      target?.delete();
    } catch {}
    throw error;
  } finally {
    input.close();
  }
}

type Progress = { scope: string; done: number; total: number; copied: number };
type Status = Progress &
  (
    | { phase: "picking" | "copying" | "failed" | "restricted" | "unsupported" }
    | { phase: "complete"; folder: string }
  );

// One picker and one writer even across rapid taps or a settings remount.
let status: Status | null = null;
const listeners = new Set<() => void>();
function publish(next: Status | null) {
  status = next;
  for (const listener of listeners) listener();
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
export function useDownloadExport() {
  return useSyncExternalStore(subscribe, () => status);
}

export async function exportDownloads() {
  if (
    Platform.OS !== "android" ||
    status?.phase === "picking" ||
    status?.phase === "copying"
  )
    return;
  const scope = currentAuthScope();
  const tracks = Object.values(useOffline.getState().downloadedTracks);
  if (!tracks.length) return;
  const progress = { scope, done: 0, total: tracks.length, copied: 0 };
  publish({ ...progress, phase: "picking" });
  let root: Directory;
  try {
    root = await Directory.pickDirectoryAsync();
  } catch {
    // Expo rejects when the user dismisses the picker.
    publish(null);
    return;
  }
  if (isRestrictedTreeUri(root.uri))
    return publish({ ...progress, phase: "restricted" });
  if (!isSupportedTreeUri(root.uri))
    return publish({ ...progress, phase: "unsupported" });

  let staged: File | undefined;
  try {
    if (scope !== currentAuthScope()) throw new Error("Account changed");
    const name = `Wavio-Export-${Date.now()}`;
    const directory = root.createDirectory(name);
    // Keep an incomplete index out of the selected folder and avoid a single
    // JSON.stringify of the whole library on the JS thread.
    const index = new File(Paths.cache, `${name}.json`);
    index.create();
    staged = index;
    let buffer = '{"version":1,"tracks":[';
    publish({ ...progress, phase: "copying" });
    for (const [i, track] of tracks.entries()) {
      if (scope !== currentAuthScope()) throw new Error("Account changed");
      try {
        const suffix = downloadedFileSuffix(track)?.toLowerCase();
        if (suffix && AUDIO.has(suffix) && isDownload(track.path, scope)) {
          const file = `${String(i + 1).padStart(4, "0")}.${suffix}`;
          const size = await copyFile(new File(track.path), directory, file);
          const json = JSON.stringify(indexEntry(track, file, suffix, size));
          buffer += (progress.copied ? "," : "") + json;
          progress.copied++;
        }
      } catch {
        // A missing file or revoked source grant must not hide other tracks.
      }
      if (buffer.length >= 64 * 1024) {
        await index.write(buffer, { append: true });
        buffer = "";
      }
      progress.done++;
      publish({ ...progress, phase: "copying" });
    }
    if (!progress.copied) throw new Error("Nothing copied");
    await index.write(`${buffer}]}`, { append: true });
    await copyFile(index, directory, INDEX);
    publish({
      ...progress,
      phase: "complete",
      folder: entryName(directory.uri),
    });
  } catch {
    publish({ ...progress, phase: "failed" });
  } finally {
    try {
      staged?.delete();
    } catch {}
  }
}
