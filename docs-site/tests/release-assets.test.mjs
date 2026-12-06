import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSafeReleaseDownloadUrl, resolveDesktopRelease } from "../src/data/release-assets.ts";

const REPO = "AquilaXk/easyhub";
const DL = `https://github.com/${REPO}/releases/download/v0.1.0`;

describe("release-assets helper", () => {
  it("validates GitHub release download URLs fail-closed", () => {
    assert.equal(isSafeReleaseDownloadUrl(`${DL}/easyhub-desktop-mac-arm64.dmg`, REPO), true);
    assert.equal(isSafeReleaseDownloadUrl("javascript:alert(1)", REPO), false);
    assert.equal(isSafeReleaseDownloadUrl("http://github.com/AquilaXk/easyhub/releases/download/v0.1.0/a.dmg", REPO), false);
    assert.equal(isSafeReleaseDownloadUrl("https://evil.example/AquilaXk/easyhub/releases/download/v0.1.0/a.dmg", REPO), false);
    assert.equal(isSafeReleaseDownloadUrl("https://github.com/other/repo/releases/download/v0.1.0/a.dmg", REPO), false);
    assert.equal(isSafeReleaseDownloadUrl("https://github.com/AquilaXk/easyhub/releases", REPO), false);
    assert.equal(isSafeReleaseDownloadUrl(null, REPO), false);
    assert.equal(isSafeReleaseDownloadUrl("", REPO), false);
  });

  it("returns null for malformed, empty, draft-only, or runtime-only release lists", () => {
    assert.equal(resolveDesktopRelease(null, REPO), null);
    assert.equal(resolveDesktopRelease({}, REPO), null);
    assert.equal(resolveDesktopRelease([], REPO), null);
    assert.equal(
      resolveDesktopRelease(
        [
          {
            tag_name: "v0.1.0",
            draft: true,
            prerelease: false,
            assets: [
              { name: "easyhub-desktop-mac-arm64.dmg", browser_download_url: `${DL}/easyhub-desktop-mac-arm64.dmg` },
            ],
          },
          {
            tag_name: "voice-runtime-v0.1.0",
            draft: false,
            prerelease: false,
            assets: [
              { name: "voice-runtime-darwin-arm64.tar.gz", browser_download_url: `${DL}/voice-runtime-darwin-arm64.tar.gz` },
            ],
          },
        ],
        REPO,
      ),
      null,
    );
  });

  it("skips drafts, prereleases, and runtime releases to match the newest published desktop release", () => {
    const payload = [
      {
        tag_name: "v0.2.0-rc.1",
        draft: false,
        prerelease: true,
        assets: [
          { name: "easyhub-desktop-mac-arm64.dmg", browser_download_url: `https://github.com/${REPO}/releases/download/v0.2.0-rc.1/easyhub-desktop-mac-arm64.dmg` },
        ],
      },
      {
        tag_name: "voice-runtime-v0.1.0",
        draft: false,
        prerelease: false,
        assets: [
          { name: "voice-runtime-darwin-arm64.tar.gz", browser_download_url: `https://github.com/${REPO}/releases/download/voice-runtime-v0.1.0/voice-runtime-darwin-arm64.tar.gz` },
        ],
      },
      {
        tag_name: "v0.1.0",
        draft: false,
        prerelease: false,
        assets: [
          { name: "easyhub-desktop-mac-arm64.dmg", browser_download_url: `${DL}/easyhub-desktop-mac-arm64.dmg` },
          { name: "easyhub-desktop-mac-x64.dmg", browser_download_url: `${DL}/easyhub-desktop-mac-x64.dmg` },
          { name: "easyhub-desktop-win-x64.exe", browser_download_url: `${DL}/easyhub-desktop-win-x64.exe` },
          { name: "easyhub-desktop-linux-x86_64.AppImage", browser_download_url: `${DL}/easyhub-desktop-linux-x86_64.AppImage` },
          { name: "easyhub-desktop-linux-amd64.deb", browser_download_url: `${DL}/easyhub-desktop-linux-amd64.deb` },
          { name: "easyhub-desktop-linux-arm64.AppImage", browser_download_url: `${DL}/easyhub-desktop-linux-arm64.AppImage` },
          { name: "easyhub-desktop-linux-arm64.deb", browser_download_url: `${DL}/easyhub-desktop-linux-arm64.deb` },
          { name: "SHA256SUMS.txt", browser_download_url: `${DL}/SHA256SUMS.txt` },
        ],
      },
    ];

    const resolved = resolveDesktopRelease(payload, REPO);
    assert.deepEqual(resolved, {
      tagName: "v0.1.0",
      assets: {
        macArm64: `${DL}/easyhub-desktop-mac-arm64.dmg`,
        macX64: `${DL}/easyhub-desktop-mac-x64.dmg`,
        winX64: `${DL}/easyhub-desktop-win-x64.exe`,
        linuxAppImage: `${DL}/easyhub-desktop-linux-x86_64.AppImage`,
        linuxDeb: `${DL}/easyhub-desktop-linux-amd64.deb`,
        linuxArm64AppImage: `${DL}/easyhub-desktop-linux-arm64.AppImage`,
        linuxArm64Deb: `${DL}/easyhub-desktop-linux-arm64.deb`,
      },
    });
  });

  it("drops unsafe asset download URLs from otherwise matching releases", () => {
    const resolved = resolveDesktopRelease(
      [
        {
          tag_name: "v0.1.0",
          draft: false,
          prerelease: false,
          assets: [
            { name: "easyhub-desktop-mac-arm64.dmg", browser_download_url: "javascript:alert(1)" },
            { name: "easyhub-desktop-win-x64.exe", browser_download_url: "https://evil.example/win.exe" },
          ],
        },
      ],
      REPO,
    );
    assert.equal(resolved, null);
  });
});
