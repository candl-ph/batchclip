import { StrictMode, useEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import './style.css';

type Source = { path: string; name: string; duration: number };
type Clip = { name: string; start: number; end: number };
type Progress = { current: number; completed: number; total: number; name: string };
type Result = { completed: string[]; cancelled: boolean; error: string | null };

const time = (n: number) => {
  const ms = Math.round(n * 1000);
  const hours = Math.floor(ms / 3600000);
  const mins = Math.floor(ms / 60000) % 60;
  const secs = Math.floor(ms / 1000) % 60;
  return [hours, mins, secs].map(x => String(x).padStart(2, '0')).join(':') + '.' + String(ms % 1000).padStart(3, '0');
};
const inputTime = (n: number) => String(Math.floor(n * 1000) / 1000);
const errorText = (e: unknown) => e instanceof Error ? e.message : String(e);

function App() {
  const player = useRef<HTMLVideoElement>(null);
  const [source, setSource] = useState<Source | null>(null);
  const [output, setOutput] = useState('');
  const [clips, setClips] = useState<Clip[]>([]);
  const [editing, setEditing] = useState<number | null>(null);
  const [name, setName] = useState('');
  const [start, setStart] = useState('0');
  const [end, setEnd] = useState('');
  const [playhead, setPlayhead] = useState(0);
  const [previewProblem, setPreviewProblem] = useState(false);
  const [dialog, setDialog] = useState(false);
  const [working, setWorking] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [result, setResult] = useState<Result | null>(null);
  const [error, setError] = useState('');

  useEffect(() => {
    const progressEvents = listen<Progress>('batchclip-progress', event => setProgress(event.payload));
    const closing = listen('batchclip-close-blocked', () => setCancelling(true));
    void progressEvents.catch(() => undefined);
    void closing.catch(() => undefined);
    return () => {
      void progressEvents.then(off => off()).catch(() => undefined);
      void closing.then(off => off()).catch(() => undefined);
    };
  }, []);

  const locked = dialog || working;

  function resetForm(duration: number, amount: number) {
    setEditing(null);
    setName('Clip ' + String(amount + 1).padStart(2, '0'));
    setStart('0');
    setEnd(inputTime(Math.min(duration, 5)));
  }

  async function openSource() {
    if (clips.length && !window.confirm('Opening a different source clears this batch. Continue?')) return;
    setError('');
    setDialog(true);
    try {
      const selected = await invoke<Source | null>('choose_source');
      if (!selected) return;
      setSource(selected);
      setClips([]);
      setResult(null);
      setPreviewProblem(false);
      setPlayhead(0);
      resetForm(selected.duration, 0);
    } catch (e) { setError(errorText(e)); }
    finally { setDialog(false); }
  }

  async function chooseFolder() {
    setError('');
    setDialog(true);
    try {
      const selected = await invoke<string | null>('choose_output');
      if (selected) setOutput(selected);
    } catch (e) { setError(errorText(e)); }
    finally { setDialog(false); }
  }

  function addClip(event: React.FormEvent) {
    event.preventDefault();
    if (!source || locked) return;
    const label = name.trim();
    const a = Number(start);
    const b = Number(end);
    if (!/^[A-Za-z0-9 _-]{1,70}$/.test(label) || /^(?:con|prn|aux|nul|(?:com|lpt)[0-9])$/i.test(label)) {
      setError('Use letters, numbers, spaces, hyphens or underscores in the clip name.');
      return;
    }
    if (!start.trim() || !end.trim() || !Number.isFinite(a) || !Number.isFinite(b) || a < 0 || b - a < .01 || b > source.duration + .000001) {
      setError('Choose a start and end within the video, at least 0.01 seconds apart.');
      return;
    }
    if (clips.some((clip, index) => clip.name.toLowerCase() === label.toLowerCase() && index !== editing)) {
      setError('Another clip already has that name.');
      return;
    }
    if (clips.length >= 100 && editing === null) { setError('This batch is limited to 100 clips.'); return; }
    const next = editing === null ? [...clips, { name: label, start: a, end: b }] :
      clips.map((clip, index) => index === editing ? { name: label, start: a, end: b } : clip);
    setClips(next);
    setError('');
    resetForm(source.duration, next.length);
  }

  function seek(pos: number) {
    if (player.current && !previewProblem && Number.isFinite(player.current.duration)) {
      player.current.currentTime = Math.min(pos, player.current.duration);
    }
  }

  async function startBatch() {
    if (locked || clips.length === 0 || !output) return;
    setError('');
    setResult(null);
    setProgress({ current: 1, completed: 0, total: clips.length, name: clips[0].name });
    setWorking(true);
    try { setResult(await invoke<Result>('start_export', { clips })); }
    catch (e) { setError(errorText(e)); }
    finally { setWorking(false); setCancelling(false); }
  }

  async function cancelBatch() {
    setCancelling(true);
    try { await invoke<void>('cancel_export'); }
    catch (e) { setError(errorText(e)); setCancelling(false); }
  }

  return <div className="app">
    <header className="top">
      <div className="branding"><span className="logo" aria-hidden="true">▸▸</span><div><h1>BatchClip</h1><span>Local video workspace</span></div></div>
      <span className="local"><i /> Offline by design</span>
    </header>
    <main>
      <section className="hero">
        <div><span className="eyebrow">MP4 BATCH EXPORT</span><h2>One recording.<br />As many clips as you need.</h2></div>
        <button className="primary" onClick={openSource} disabled={locked}>{source ? 'Change video' : 'Open an MP4'} <span aria-hidden="true">↗</span></button>
      </section>
      <div className="grid">
        <section className="panel preview">
          <div className="panel-head"><h3>01 <span>Source video</span></h3>{source && <span className="chip">{time(source.duration)}</span>}</div>
          {source ? <>
            <video key={source.path} ref={player} src={convertFileSrc(source.path)} controls preload="metadata"
              onTimeUpdate={() => setPlayhead(player.current?.currentTime ?? 0)} onError={() => setPreviewProblem(true)} />
            <div className="source"><strong title={source.name}>{source.name}</strong><span>{time(playhead)}</span></div>
            {previewProblem && <p className="note">This Windows video codec cannot be previewed here. You can still enter times manually and export with FFmpeg.</p>}
          </> : <div className="blank"><b aria-hidden="true">▷</b><strong>Open a video to begin</strong><p>Your original always stays untouched.</p><button onClick={openSource} disabled={locked}>Browse local files</button></div>}
          <form className="editor" onSubmit={addClip}>
            <fieldset disabled={!source || locked}>
              <legend>{editing === null ? 'Mark a clip' : 'Edit clip'}</legend>
              <label>Clip name<input value={name} onChange={e => setName(e.target.value)} maxLength={70} placeholder="Intro highlight" /></label>
              <div className="times">
                <label>Start (seconds)<div><input type="number" min="0" step="0.001" value={start} onChange={e => setStart(e.target.value)} /><button type="button" disabled={previewProblem} onClick={() => setStart(inputTime(player.current?.currentTime ?? 0))}>Use playhead</button></div></label>
                <label>End (seconds)<div><input type="number" min="0" step="0.001" value={end} onChange={e => setEnd(e.target.value)} /><button type="button" disabled={previewProblem} onClick={() => setEnd(inputTime(player.current?.currentTime ?? 0))}>Use playhead</button></div></label>
              </div>
              <div className="form-actions"><button type="submit" className="secondary">{editing === null ? '+ Add clip' : 'Save clip'}</button>{editing !== null && <button type="button" onClick={() => resetForm(source?.duration ?? 0, clips.length)}>Cancel edit</button>}</div>
            </fieldset>
          </form>
        </section>
        <section className="panel queue">
          <div className="panel-head"><h3>02 <span>Export queue</span></h3><span className="chip">{clips.length} {clips.length === 1 ? 'clip' : 'clips'}</span></div>
          <div className="rows">
            {clips.length ? <ol>{clips.map((clip, index) => <li key={index}><span className="order">{String(index + 1).padStart(2, '0')}</span><div><strong>{clip.name}.mp4</strong><small>{time(clip.start)} → {time(clip.end)}</small></div><button className="small" aria-label={'Edit '+clip.name} disabled={locked} onClick={() => { setEditing(index); setName(clip.name); setStart(String(clip.start)); setEnd(String(clip.end)); seek(clip.start); }}>Edit</button><button className="small" aria-label={'Remove '+clip.name} disabled={locked} onClick={() => {const next = clips.filter((_, i) => i !== index); setClips(next); resetForm(source?.duration ?? 0, next.length);}}>×</button></li>)}</ol> :
              <div className="empty"><strong>No clips in this batch</strong><p>Mark a time range on the left and add it to the queue.</p></div>}
          </div>
          <div className="outputs">
            <label htmlFor="out-folder">Export folder</label>
            <button id="out-folder" className="folder" title={output} disabled={locked} onClick={chooseFolder}>{output || 'Choose a local folder'} <span aria-hidden="true">↗</span></button>
            <div className="export">
              <button className="primary" disabled={locked || clips.length === 0 || !output} onClick={startBatch}>Export {clips.length ? clips.length + (clips.length === 1 ? ' clip' : ' clips') : 'clips'}</button>
              {working && <button disabled={cancelling} onClick={cancelBatch}>{cancelling ? 'Stopping…' : 'Cancel export'}</button>}
            </div>
            {working && progress && <div role="status" className="report"><progress max={progress.total} value={progress.completed} /><p>{cancelling ? 'Stopping the current export…' : `Clip ${progress.current} of ${progress.total}: ${progress.name}`}</p></div>}
            {result && <div role="status" className="report"><strong>{result.cancelled ? 'Export canceled' : result.error ? 'Export stopped' : 'Export complete'}</strong><p>{result.completed.length} of {clips.length} saved. {result.error ?? ''}</p></div>}
            {error && <p role="alert" className="error">{error}</p>}
          </div>
        </section>
      </div>
      <footer>BatchClip · Windows preview · Exports MP4 with H.264 video and optional audio</footer>
    </main>
  </div>;
}

createRoot(document.getElementById('root')!).render(<StrictMode><App /></StrictMode>);
