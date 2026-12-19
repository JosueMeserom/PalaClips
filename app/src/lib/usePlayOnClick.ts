import { useEffect, useState } from "react";
import { DEFAULT_PLAYER, getPlayer } from "./ipc.ts";

export function usePlayOnClick(): boolean {
  const [playOnClick, setPlayOnClick] = useState(DEFAULT_PLAYER.play_on_click);
  useEffect(() => {
    getPlayer().then(
      (player) => setPlayOnClick(player.play_on_click),
      () => undefined,
    );
  }, []);
  return playOnClick;
}
