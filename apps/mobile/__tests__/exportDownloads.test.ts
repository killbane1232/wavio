import { exportDownloads } from "@/services/offline/exportDownloads";
import type { OfflineTrack } from "@/stores/offline";

const mockFiles = new Map<string, Buffer>();
const mockPicker = jest.fn();
const mockOpen = jest.fn();
const mockRead = jest.fn();
const mockDelete = jest.fn();
const mockTracks: Record<string, OfflineTrack> = {};
let mockScope = "active_user";
let mockFail = "";

jest.mock("react-native", () => ({ Platform: { OS: "android" } }));
jest.mock("@/stores/app", () => ({}));
jest.mock("@/stores/auth", () => ({ currentAuthScope: () => mockScope }));
jest.mock("@/stores/offline", () => ({
  __esModule: true,
  default: { getState: () => ({ downloadedTracks: mockTracks }) },
}));
jest.mock("expo-file-system", () => {
  class File {
    uri: string;
    constructor(...segments: string[]) {
      this.uri = segments.join("/");
    }
    get size() {
      return mockFiles.get(this.uri)?.length;
    }
    create() {
      if (mockFiles.has(this.uri)) throw new Error("exists");
      mockFiles.set(this.uri, Buffer.alloc(0));
    }
    delete() {
      mockDelete(this.uri);
      mockFiles.delete(this.uri);
    }
    async write(chunk: string | Uint8Array, { append }: { append: boolean }) {
      const prefix = append ? mockFiles.get(this.uri) : undefined;
      mockFiles.set(
        this.uri,
        Buffer.concat([prefix ?? Buffer.alloc(0), Buffer.from(chunk)]),
      );
    }
    open(mode: string) {
      const bytes = mockFiles.get(this.uri);
      if (!bytes) throw new Error("missing");
      mockOpen(this.uri, mode);
      let offset = 0;
      const source = this;
      return {
        get size() {
          return source.size;
        },
        readBytes: async (length: number) => {
          if (mode !== "r") throw new Error("not readable");
          mockRead(length);
          const data = bytes.subarray(offset, offset + length);
          offset += data.length;
          return data;
        },
        writeBytes: async (data: Uint8Array) => {
          if (mode !== "w" || (mockFail && this.uri.endsWith(mockFail)))
            throw new Error("write failed");
          await this.write(data, { append: true });
        },
        close: () => {},
      };
    }
  }
  class Directory {
    uri: string;
    constructor(...segments: string[]) {
      this.uri = segments.join("/");
    }
    static pickDirectoryAsync = () => mockPicker();
    createFile(name: string) {
      const target = new File(`${this.uri}%2F${name}`);
      target.create();
      return target;
    }
  }
  return {
    File,
    Directory,
    Paths: { document: "file:///doc", cache: "file:///cache" },
    FileMode: { ReadOnly: "r", WriteOnly: "w" },
  };
});

const root =
  "content://com.android.externalstorage.documents/tree/primary%3AMusic";
const privateTrack = "file:///doc/offline/active_user/track-1.mp3";
const externalTrack = `${root}/document/primary%3AMusic%2Factive_user%2FArtist%2FAlbum%2FSong.flac`;
const dest = `${root}/document/primary%3AMusic%2FWavio-Export-101`;
const index = `${dest}%2Fwavio-offline.json`;
const original: OfflineTrack = {
  id: "track-1",
  title: "Test",
  artist: "AC/DC",
  album: "Album",
  albumId: "al-1234",
  coverArt: "co-1",
  track: 5,
  year: 2005,
  duration: 123.2,
  genre: "Rock",
  downloadedAt: "today",
  path: privateTrack,
  size: 3,
};

beforeEach(() => {
  jest.spyOn(Date, "now").mockReturnValue(101);
  mockScope = "active_user";
  mockFail = "";
  mockFiles.clear();
  mockOpen.mockClear();
  mockRead.mockClear();
  mockDelete.mockClear();
  mockPicker.mockReset();
  mockPicker.mockResolvedValue({
    uri: root,
    createDirectory: (name: string) => {
      const { Directory } = jest.requireMock("expo-file-system");
      return new Directory(`${root}/document/primary%3AMusic%2F${name}`);
    },
  });
  for (const id of Object.keys(mockTracks)) delete mockTracks[id];
  mockFiles.set(privateTrack, Buffer.from("123"));
  mockTracks.one = original;
});
afterEach(() => jest.restoreAllMocks());

it("exports private and SAF files in bounded chunks with a minimal index, once per run", async () => {
  const bytes = Buffer.alloc(700000, 42);
  mockFiles.set(externalTrack, bytes);
  mockTracks.two = {
    ...original,
    id: "https://server/item?token=hidden",
    title: "file:///private/hidden",
    albumId: "../other",
    coverArt: "content://other",
    artist: "Authorization: Bearer hidden",
    album: "api_key=hidden",
    path: externalTrack,
    sourceSuffix: "wav",
    fileSuffix: "FLAC",
    size: bytes.length,
    metadata: { username: "hidden", token: "hidden" },
  };
  await Promise.all([exportDownloads(), exportDownloads()]);
  expect(mockPicker).toHaveBeenCalledTimes(1);
  expect(mockFiles.get(`${dest}%2F0001.mp3`)).toEqual(
    mockFiles.get(privateTrack),
  );
  expect(mockFiles.get(`${dest}%2F0002.flac`)?.equals(bytes)).toBe(true);
  expect(Math.max(...mockRead.mock.calls.map(([n]) => n))).toBeLessThanOrEqual(
    256 * 1024,
  );
  expect(mockOpen).toHaveBeenCalledWith(privateTrack, "r");
  expect(mockOpen).toHaveBeenCalledWith(externalTrack, "r");
  expect(mockDelete.mock.calls).toEqual([
    ["file:///cache/Wavio-Export-101.json"],
  ]);
  expect(JSON.parse(mockFiles.get(index)?.toString() ?? "")).toEqual({
    version: 1,
    tracks: [
      {
        file: "0001.mp3",
        id: "track-1",
        title: "Test",
        artist: "AC/DC",
        album: "Album",
        albumId: "al-1234",
        duration: 123,
        track: 5,
        year: 2005,
        genre: "Rock",
        coverArt: "co-1",
        fileSuffix: "mp3",
        size: 3,
      },
      {
        file: "0002.flac",
        title: "0002.flac",
        duration: 123,
        track: 5,
        year: 2005,
        genre: "Rock",
        fileSuffix: "flac",
        size: bytes.length,
      },
    ],
  });
});

it("skips broken, foreign and unsafe paths and keeps five-digit filenames", async () => {
  delete mockTracks.one;
  for (let i = 1; i < 10000; i++) {
    mockTracks[i] = { ...original, path: "file:///doc/offline/other/one.mp3" };
  }
  mockTracks[1].path = "file:///doc/offline/active_user/%2E%2E/secret.mp3";
  mockTracks[2].path = "file:///doc/offline/active_user/missing.mp3";
  mockTracks[3].path = "https://server/download.mp3";
  mockTracks[4].path = "content://arbitrary.provider/documents/private.mp3";
  mockTracks[5].path = "file:///doc/offline/active_user/state.json";
  mockTracks[5].fileSuffix = "mp3";
  mockTracks[10000] = original;
  await exportDownloads();
  expect([...mockFiles.keys()]).toEqual([
    privateTrack,
    `${dest}%2F10000.mp3`,
    index,
  ]);
  const manifest = JSON.parse(mockFiles.get(index)?.toString() ?? "");
  expect(manifest.tracks.map((t: { file: string }) => t.file)).toEqual([
    "10000.mp3",
  ]);
});

it("streams a large UTF-8 index and preserves remapped IDs independent of filename", async () => {
  const title = "Музыка".repeat(140);
  for (let i = 0; i < 160; i++) {
    mockTracks[`new-${i}`] = {
      ...original,
      id: `new-${i}`,
      title,
      metadata: { legacyId: "track-1" },
    };
  }
  await exportDownloads();
  const data = mockFiles.get(index);
  expect(data?.length).toBeGreaterThan(256 * 1024);
  const manifest = JSON.parse(data?.toString() ?? "");
  expect(manifest.tracks).toHaveLength(161);
  expect(manifest.tracks[160]).toMatchObject({
    file: "0161.mp3",
    id: "new-159",
    title,
  });
  expect(manifest.tracks[160]).not.toHaveProperty("metadata");
});

it("removes a partial copy and never deletes or overwrites the original", async () => {
  mockFail = "0001.mp3";
  await exportDownloads();
  expect([...mockFiles.keys()]).toEqual([privateTrack]);
  expect(mockDelete).toHaveBeenCalledWith(`${dest}%2F0001.mp3`);
  expect(mockFiles.get(privateTrack)?.toString()).toBe("123");
});

it("does not publish an incomplete index if the destination fills up", async () => {
  mockFail = "wavio-offline.json";
  await exportDownloads();
  expect(mockFiles.has(index)).toBe(false);
  expect(mockFiles.get(privateTrack)?.toString()).toBe("123");
});

it("stops on picker cancellation, cloud locations or an account switch", async () => {
  mockPicker.mockRejectedValueOnce(new Error("cancelled"));
  await exportDownloads();
  mockPicker.mockResolvedValueOnce({ uri: "content://cloud/tree/folder" });
  await exportDownloads();
  const switching = exportDownloads();
  mockScope = "other";
  await switching;
  expect(mockOpen).not.toHaveBeenCalled();
  expect(mockDelete).not.toHaveBeenCalled();
});
