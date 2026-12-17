// 앱 안 자동 업데이트(v0.1.2). Tauri updater 플러그인이 GitHub Releases의 latest.json을 확인하고,
// 사용자가 누르면 설치 파일을 받아 서명을 검증한 뒤 설치 파일을 실행한다.
// Windows에서는 설치 파일을 실행하는 순간 앱이 스스로 종료되고, 설치가 끝나면 설치 파일이 앱을 다시 실행한다.
// 그래서 설치 파일을 넘긴 뒤의 실패(디스크 부족 등)는 앱이 알 수 없고 설치 프로그램 화면에 나온다.
import { useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { check, type DownloadEvent, type Update } from "@tauri-apps/plugin-updater";
import { flushSettings } from "../../settings/api";
import { getScanStatus } from "../scan/api";
import { releaseUpdateSlot, reserveUpdateSlot } from "../programs/api";

const CHECK_TIMEOUT_MS = 30_000;
// 설치 파일은 수 MB다. 느린 연결도 기다리되 끝없이 멈춰 있지는 않게 한다.
const DOWNLOAD_TIMEOUT_MS = 10 * 60_000;
/** 받은 뒤 휴지통 삭제가 돌고 있으면 이 간격으로 끝났는지 본다. */
const DELETE_POLL_MS = 1000;

export type UpdateState =
  | { phase: "none" }
  /** scanRunning: 업데이트를 누른 때 스캔 중이라 시작하지 않았다. */
  | { phase: "available"; version: string; scanRunning: boolean }
  /** total: 서버가 크기를 알려 주지 않으면 null(진행 막대를 끝없이 움직이게 그린다). */
  | { phase: "downloading"; version: string; downloaded: number; total: number | null }
  /** 다 받았지만 휴지통으로 옮기는 중이라 끝나기를 기다린다(설치하면 앱이 바로 닫히므로). */
  | { phase: "waitingDelete"; version: string }
  | { phase: "waitingUninstall"; version: string }
  /** 다 받았다. 설치 파일을 실행한다. 곧 앱이 닫힌다. */
  | { phase: "installing"; version: string }
  | { phase: "failed"; version: string };

// 화면이 다시 그려져도(StrictMode의 이중 실행 등) 한 실행에서 확인은 한 번만 한다.
let checking: Promise<Update | null> | null = null;

function checkOnce(): Promise<Update | null> {
  checking ??= check({ timeout: CHECK_TIMEOUT_MS }).catch((err) => {
    // 자동 확인 실패(인터넷 없음, 서버 응답 없음 등)는 사용자가 할 일이 없으므로 화면에 띄우지 않는다.
    console.warn("업데이트를 확인하지 못했습니다.", err);
    return null;
  });
  return checking;
}

export function useUpdate() {
  const [state, setState] = useState<UpdateState>({ phase: "none" });
  const updateRef = useRef<Update | null>(null);
  const busyRef = useRef(false);

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    void checkOnce().then((update) => {
      if (!active || !update) return;
      updateRef.current = update;
      setState({ phase: "available", version: update.version, scanRunning: false });
    });
    return () => {
      active = false;
    };
  }, []);

  const install = useCallback(async () => {
    const update = updateRef.current;
    // 두 번 눌러도 한 번만 받는다.
    if (!update || busyRef.current) return;
    busyRef.current = true;
    const version = update.version;
    let reserved = false;
    try {
      // 설치하면 앱이 바로 닫히므로, 스캔 중이면 시작하지 않는다(결과를 잃지 않게).
      const status = await getScanStatus();
      if (status.runningScanId !== null) {
        setState({ phase: "available", version, scanRunning: true });
        return;
      }
      let downloaded = 0;
      let total: number | null = null;
      setState({ phase: "downloading", version, downloaded, total });
      // 받기와 설치를 나눈다: 받는 동안 사용자가 휴지통 삭제를 시작했을 수 있다.
      await update.download(
        (event: DownloadEvent) => {
          if (event.event === "Started") {
            total = event.data.contentLength ?? null;
          } else if (event.event === "Progress") {
            downloaded += event.data.chunkLength;
          } else {
            return;
          }
          setState({ phase: "downloading", version, downloaded, total });
        },
        { timeout: DOWNLOAD_TIMEOUT_MS },
      );
      // 설치는 앱을 곧바로 끝낸다(창 닫기 막기를 거치지 않는다). 옮기는 중이면 끝날 때까지 기다린다.
      // 옮기던 파일이 결과를 기록하지 못하고 "확인 필요"가 되지 않게.
      if ((await getScanStatus()).deleting) {
        setState({ phase: "waitingDelete", version });
        while ((await getScanStatus()).deleting) {
          await new Promise((resolve) => setTimeout(resolve, DELETE_POLL_MS));
        }
      }
      // 제거 프로그램이 실행 중이면 끝날 때까지 기다린다(v0.7 설계 U7). 슬롯을 잡은 뒤에는 새 제거를 시작할 수 없다.
      // 설치하다 실패하면 아래 catch에서 놓는다.
      if (!(await reserveUpdateSlot())) {
        setState({ phase: "waitingUninstall", version });
        while (!(await reserveUpdateSlot())) {
          await new Promise((resolve) => setTimeout(resolve, DELETE_POLL_MS));
        }
      }
      reserved = true;
      setState({ phase: "installing", version });
      // 방금 바꾼 테마·언어 저장이 끝난 뒤에 닫히게 한다.
      await flushSettings();
      await update.install();
      // Windows에서는 여기까지 오기 전에 앱이 종료된다.
    } catch (err) {
      // 다운로드 실패, 시간 초과, 서명 불일치, 설치 파일 실행 실패가 여기로 온다.
      console.error("업데이트하지 못했습니다.", err);
      if (reserved) void releaseUpdateSlot().catch(() => {});
      setState({ phase: "failed", version });
    } finally {
      busyRef.current = false;
    }
  }, []);

  /** 이번 실행 동안만 알림을 숨긴다. 다음 실행 때 다시 확인한다. */
  const dismiss = useCallback(() => setState({ phase: "none" }), []);

  return { state, install, dismiss };
}
