import type { Messages } from "./ko";

// 영어 문구. `satisfies Messages`가 ko.ts와 키 구조를 비교해
// 빠진 키나 ko.ts에 없는 키가 있으면 컴파일 오류를 낸다.
export const en = {
  app: {
    name: "Bium",
    tagline: "A disk cleaner that shows what fills your PC and frees space safely",
  },
  common: {
    close: "Close",
  },
  language: {
    label: "Language",
  },
  theme: {
    label: "Theme",
    system: "System",
    light: "Light",
    dark: "Dark",
  },
  update: {
    available: "Bium {{version}} is available.",
    install: "Update now",
    later: "Later",
    downloading: "Downloading {{version}}…",
    scanRunning: "You can update after the scan finishes. Bium closes briefly while updating.",
    installing: "Verifying the signature and starting the installer. Bium will close and reopen.",
    failed: "The update failed. Try again, or download the installer from GitHub Releases.",
    retry: "Try again",
  },
  settings: {
    saveFailed: "Your settings could not be saved. They apply now, but Bium will open with the previous settings next time.",
  },
  scan: {
    pick: "Choose a folder to scan",
    pickTitle: "Choose a folder or drive to scan",
    cancel: "Cancel",
    cancelling: "Cancelling…",
    idleHint: "Choose a folder or a drive (such as C:\\) to see what takes up space.",
    running: "Scanning: {{path}}",
    runningDetached: "A scan is in progress. Results will appear when it finishes.",
    filesScanned: "Files checked: {{n}}",
    progressLabel: "Scan progress (estimate)",
    estimatedProgress: "About {{percent}} · {{size}} of {{total}} used (estimated from drive usage)",
    elapsed: "Elapsed: {{time}}",
    resultTitle: "Scan result",
    totalSize: "Total size",
    fileCount: "Files",
    partialCancelled: "The scan was cancelled, so this result covers only part of the folder.",
    partialSkipped: "Items that could not be read: {{n}}. This result covers only part of the folder.",
    logicalSizeNote:
      "Sizes are the sum of file sizes. Actual disk usage and the space freed by deleting may differ.",
    errorCode: "Error code: {{code}}",
    errors: {
      cancelled: "The scan was cancelled.",
      notFound: "The folder could not be found.",
      notADirectory: "This is not a folder. Choose a folder or a drive.",
      rootIsLink:
        "Folders that point elsewhere (symbolic links, junctions) are not scanned. Choose the original folder.",
      rootIsCloudOnly: "Cloud folders that are not downloaded to this PC are not scanned.",
      accessDenied: "You do not have permission to access this folder.",
      alreadyRunning: "A scan is already running. Wait for it to finish or cancel it first.",
      other: "Something went wrong during the scan.",
    },
  },
  list: {
    location: "Current location",
    itemCount: "Items: {{n}}",
    name: "Name",
    size: "Size",
    share: "Share",
    files: "Files",
    loading: "Loading…",
    empty: "This folder is empty.",
    emptyIncomplete: "No items were read. This folder could not be read completely.",
    incompleteNotice: "Part of this folder could not be read, so its size may be smaller than the actual size.",
    badgeIncomplete: "Partial",
    badgeLink: "Link",
    badgeCloud: "Cloud",
    errors: {
      staleScan: "This scan result is no longer available. Please scan again.",
      invalidNode: "The item could not be found.",
      other: "Could not load the list.",
    },
  },
  skipped: {
    title: "Items that could not be read ({{n}})",
    prev: "Previous",
    next: "Next",
    range: "{{from}}–{{to}} of {{total}}",
    reasons: {
      accessDenied: "Access denied",
      notFound: "Removed during scan",
      cloudNotLocal: "Cloud only",
      other: "Other error",
    },
  },
} satisfies Messages;
