import { useEffect, useRef, useState } from "react";
import { errorText } from "./i18n.ts";
import { type ExportFinished, cancelExport, joinClips, onExportFinished, onExportProgress } from "./ipc.ts";

export interface JoinJob {
  id: number;
  progress: number;
}

const STARTING = -1;

export function useJoin(onDone: (path: string) => void, onError: (message: string) => void) {
  const [job, setJob] = useState<JoinJob | null>(null);
  const current = useRef<number | null>(null);
  const early = useRef<ExportFinished | null>(null);
  const settle = useRef<(done: ExportFinished) => void>(() => undefined);
  settle.current = (done) => {
    current.current = null;
    early.current = null;
    setJob(null);
    if (done.path) onDone(done.path);
    else if (done.error && done.error.code !== "export_cancelled") onError(errorText(done.error));
  };

  useEffect(() => {
    const progress = onExportProgress((id, value) =>
      setJob((running) => (running?.id === id ? { id, progress: value } : running)),
    );
    const finished = onExportFinished((done) => {
      if (done.id === current.current) settle.current(done);
      else early.current = done;
    });
    return () => {
      progress.then((stop) => stop());
      finished.then((stop) => stop());
    };
  }, []);

  const join = (paths: string[], name: string) => {
    setJob({ id: STARTING, progress: 0 });
    joinClips(paths, name).then(
      (id) => {
        current.current = id;
        if (early.current?.id === id) settle.current(early.current);
        else setJob({ id, progress: 0 });
      },
      (failure) => {
        setJob(null);
        onError(errorText(failure));
      },
    );
  };
  const cancel = () => {
    if (job && job.id !== STARTING) cancelExport(job.id).catch(() => undefined);
  };
  return { job, join, cancel };
}
