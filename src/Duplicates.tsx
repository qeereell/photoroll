import {useEffect, useLayoutEffect, useRef, useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {Copy, FolderOpen, ImageOff, Scan, Square} from 'lucide-react';
import {api, fileName, assetUrl, readableError} from './api';
import type {Photo} from './api';
import Viewer from './Viewer';
import DuplicateComparison from './DuplicateComparison';
import type {DuplicateMember as Member} from './DuplicateComparison';
import './duplicates.css';

type Group = {index: number; size: number; count: number; members: Member[]};
type Progress = {
  id: number;
  status: 'idle' | 'running' | 'cancelling' | 'cancelled' | 'failed' | 'complete';
  phase: 'inventory' | 'hash' | 'verify';
  total: number;
  processed: number;
  inspected: number;
  skipped: number;
  issues: string[];
  failure: string | null;
  groups: number;
  files: number;
};

const pageSize = 20;
const memberPage = 12;
const number = new Intl.NumberFormat('ru-RU');
const phases = {
  inventory: 'Проверяем доступность фотографий',
  hash: 'Читаем файлы одинакового размера',
  verify: 'Сверяем файлы побайтово',
};
const active = (p: Progress | null) => p?.status === 'running' || p?.status === 'cancelling';

function Preview({member, onOpen}: {member: Member; onOpen: () => void}) {
  const button = useRef<HTMLButtonElement>(null);
  const [src, setSrc] = useState('');
  const [failure, setFailure] = useState('');

  useEffect(() => {
    let mounted = true;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      void api.preview(member.id, 512).then(
        preview => { if (mounted) setSrc(assetUrl(preview.path)); },
        e => { if (mounted) setFailure(readableError(e)); },
      );
    }, {rootMargin: '100px'});
    if (button.current) observer.observe(button.current);
    return () => { mounted = false; observer.disconnect(); };
  }, [member.id, member.revision]);

  return <button ref={button} type="button" className="duplicate-preview"
    aria-label={`Открыть фотографию ${member.path}`} title={failure || undefined} onClick={onOpen}>
    {failure ? <span><ImageOff size={20} aria-hidden="true"/>Нет превью</span>
      : src && <img src={src} alt="" onError={() => setFailure('Не удалось показать миниатюру.')}/>}
  </button>;
}

function CopyGroup({group, jobId, onOpen, onCompare}: {
  group: Group;
  jobId: number;
  onOpen: (member: Member) => void;
  onCompare: (pair: [Member, Member], opener: HTMLButtonElement) => void;
}) {
  const [members, setMembers] = useState(group.members);
  const [morePending, setMorePending] = useState(false);
  const [revealPending, setRevealPending] = useState<number | null>(null);
  const [error, setError] = useState('');
  const [selected, setSelected] = useState<number[]>([]);
  const pair = group.count === 2 ? members : members.filter(member => selected.includes(member.id));

  async function more() {
    setMorePending(true);
    setError('');
    try {
      const next = await invoke<Member[]>('duplicate_members', {id: jobId, index: group.index, offset: members.length});
      setMembers([...members, ...next]);
    } catch (e) {
      setError(readableError(e));
    } finally {
      setMorePending(false);
    }
  }

  async function reveal(id: number) {
    setRevealPending(id);
    setError('');
    try {
      await invoke('duplicate_reveal', {id});
    } catch (e) {
      setError(readableError(e));
    } finally {
      setRevealPending(null);
    }
  }

  return <article className="duplicate-group" aria-labelledby={`duplicate-group-${group.index}`}>
    <header>
      <h2 id={`duplicate-group-${group.index}`}>Группа {number.format(group.index + 1)}</h2>
      <p>{number.format(group.count)} файлов · {number.format(group.size)} Б каждый</p>
      <button type="button" className="duplicate-compare-button" disabled={pair.length !== 2}
        onClick={event => onCompare([pair[0], pair[1]], event.currentTarget)}>Сравнить две копии</button>
    </header>
    {group.count > 2 && <p className="duplicate-selection-hint">Выберите две копии для сравнения · {selected.length} из 2</p>}
    <ul className="duplicate-members">
      {members.map(member => <li key={member.id}>
        <Preview member={member} onOpen={() => onOpen(member)}/>
        <div className="duplicate-file">
          <strong>{fileName(member.path)}</strong>
          <p className="file-path" title={member.path}>{member.path}</p>
          {group.count > 2 && <label className="duplicate-select">
            <input type="checkbox" checked={selected.includes(member.id)}
              aria-label={`Выбрать для сравнения ${member.path}`}
              disabled={selected.length === 2 && !selected.includes(member.id)}
              onChange={() => setSelected(ids => ids.includes(member.id)
                ? ids.filter(id => id !== member.id) : [...ids, member.id])}/>
            Выбрать для сравнения
          </label>}
          <button type="button" disabled={revealPending !== null} onClick={() => void reveal(member.id)}
            aria-label={`Показать в Проводнике ${member.path}`}>
            <FolderOpen size={16}/>Показать в Проводнике
          </button>
        </div>
      </li>)}
    </ul>
    {members.length < group.count && <button type="button" className="text-button duplicate-more"
      disabled={morePending} onClick={() => void more()}>
      Показать ещё {Math.min(memberPage, group.count - members.length)}
    </button>}
    {error && <p className="duplicate-error" role="alert">{error}</p>}
  </article>;
}

export default function Duplicates({hasRoots, onPhotoChanged}: {hasRoots: boolean; onPhotoChanged: () => void}) {
  const [progress, setProgress] = useState<Progress | null>(null);
  const [offset, setOffset] = useState(0);
  const [result, setResult] = useState<{id: number; offset: number; groups: Group[]} | null>(null);
  const [error, setError] = useState('');
  const [pending, setPending] = useState(false);
  const [photo, setPhoto] = useState<Photo | null>(null);
  const [comparison, setComparison] = useState<{jobId: number; group: Group; pair: [Member, Member]} | null>(null);
  const [notice, setNotice] = useState('');
  const opening = useRef(0);
  const comparisonOpener = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const focusHeadingAfterRecycle = useRef(false);
  const scroll = useRef<HTMLDivElement>(null);
  const isActive = active(progress);
  const completeId = progress?.status === 'complete' ? progress.id : null;

  useEffect(() => {
    if (pending || (progress && !isActive)) return;
    let mounted = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const job = await invoke<Progress>('duplicate_status');
        if (mounted) setProgress(job);
        if (!active(job)) return;
      } catch (e) {
        if (mounted) setError(readableError(e));
      }
      if (mounted) timer = setTimeout(refresh, 250);
    }
    void refresh();
    return () => { mounted = false; clearTimeout(timer); };
  }, [pending, isActive, progress?.id]); // Status updates of the same active job share one polling loop.

  useEffect(() => {
    if (completeId === null || !progress?.groups) return;
    let mounted = true;
    void invoke<Group[]>('duplicate_groups', {id: completeId, offset}).then(
      groups => { if (mounted) setResult({id: completeId, offset, groups}); },
      e => { if (mounted) setError(readableError(e)); },
    );
    return () => { mounted = false; };
  }, [completeId, offset, progress?.groups, progress?.files]);

  useEffect(() => () => { opening.current += 1; }, []);

  useLayoutEffect(() => {
    if (!comparison && focusHeadingAfterRecycle.current) {
      focusHeadingAfterRecycle.current = false;
      heading.current?.focus();
    }
  }, [comparison]);

  async function control(action: 'start' | 'cancel') {
    setError('');
    setNotice('');
    setPending(true);
    try {
      const job = await invoke<Progress>(`duplicate_${action}`, action === 'cancel' ? {id: progress?.id} : {});
      if (action === 'start') setOffset(0);
      setProgress(job);
    } catch (e) {
      setError(readableError(e));
    } finally {
      setPending(false);
    }
  }

  async function open(member: Member) {
    const current = ++opening.current;
    setError('');
    try {
      const item = await api.photo(member.id);
      if (current !== opening.current) return;
      if (item.content_revision !== member.revision) {
        setError('Фотография изменилась. Запустите поиск ещё раз.');
        return;
      }
      setPhoto(item);
    } catch (e) {
      if (current === opening.current) setError(readableError(e));
    }
  }

  function turnPage(next: number) {
    setOffset(next);
    scroll.current?.scrollTo(0, 0);
    heading.current?.focus();
  }

  async function recycle(keepId: number, recycleId: number) {
    if (!comparison) return;
    const {jobId, group} = comparison;
    const args = {id: jobId, index: group.index, keepId, recycleId};
    let updated: Progress;
    try {
      updated = await invoke<Progress>('duplicate_recycle', args);
    } catch (value) {
      const refreshed = await invoke<Progress>('duplicate_status').catch(() => null);
      if (refreshed && (refreshed.id !== jobId || refreshed.files !== progress?.files)) {
        applyRecycleProgress(refreshed);
        setError(readableError(value));
        return;
      }
      throw value;
    }
    applyRecycleProgress(updated);
    setNotice('Одна копия перемещена в корзину Windows.');
  }

  function applyRecycleProgress(updated: Progress) {
    focusHeadingAfterRecycle.current = true;
    setResult(null);
    setProgress(updated);
    setOffset(value => Math.min(value, Math.max(0, Math.ceil(updated.groups / pageSize) - 1) * pageSize));
    setComparison(null);
    onPhotoChanged();
  }

  const groups = result?.id === completeId && result?.offset === offset ? result.groups : [];
  return <section className="duplicates" aria-labelledby="duplicates-title">
    <header className="duplicate-heading">
      <div>
        <h1 id="duplicates-title" ref={heading} tabIndex={-1}>Дубль</h1>
        <p>Поиск одинаковых файлов среди фотографий из подключённых папок.</p>
      </div>
      {isActive
        ? <button type="button" onClick={() => void control('cancel')} disabled={pending || progress?.status === 'cancelling'}>
          <Square size={16}/>Отменить поиск
        </button>
        : <button type="button" className="primary" onClick={() => void control('start')}
          disabled={pending || !hasRoots || !progress}>
          <Scan size={18}/>Сканировать дубликаты
        </button>}
    </header>

    <div className="duplicate-scroll" ref={scroll}>
      {isActive && progress && <div className="duplicate-progress">
        <p role="status">{progress.status === 'cancelling' ? 'Отменяем поиск…' : phases[progress.phase]}</p>
        <progress aria-label={phases[progress.phase]} max={progress.total || 1}
          value={progress.total > 0 ? progress.processed : undefined}/>
        {progress.total > 0 && <p>{number.format(progress.processed)} из {number.format(progress.total)}</p>}
      </div>}
      {error && <p className="duplicate-error" role="alert">{error}</p>}
      {notice && <p className="duplicate-summary" role="status">{notice}</p>}
      {progress?.status === 'failed' && <p className="duplicate-error" role="alert">Поиск прерван. {progress.failure}</p>}
      {progress?.status === 'cancelled' && <p className="duplicate-summary" role="status">Поиск отменён.</p>}
      {progress?.status === 'idle' && <div className="empty-state">
        <Copy size={30} aria-hidden="true"/>
        <h2>{hasRoots ? 'Поиск запускается вручную' : 'Подключите папку с фотографиями'}</h2>
      </div>}
      {progress?.status === 'complete' && <div className="duplicate-summary">
        <p role="status">{progress.groups > 0
          ? `Найдено групп: ${number.format(progress.groups)} · Файлов в группах: ${number.format(progress.files)}`
          : 'Точные копии не найдены.'}</p>
        <p>Просмотрено фотографий: {number.format(progress.inspected)}</p>
        {progress.skipped > 0 && <details>
          <summary>Пропущено файлов: {number.format(progress.skipped)}</summary>
          <ul>{progress.issues.map(issue => <li key={issue}>{issue}</li>)}</ul>
          {progress.skipped > progress.issues.length && <p>Показаны первые {progress.issues.length} ошибок.</p>}
        </details>}
      </div>}
      {completeId !== null && groups.map(group =>
        <CopyGroup key={`${completeId}:${group.index}:${group.count}`} group={group} jobId={completeId} onOpen={open}
          onCompare={(pair, opener) => {
            comparisonOpener.current = opener;
            setNotice('');
            setError('');
            setComparison({jobId: completeId, group, pair});
          }}/>)}
      {progress?.status === 'complete' && progress.groups > pageSize && <nav className="duplicate-pages" aria-label="Страницы групп">
        <button type="button" disabled={!offset} onClick={() => turnPage(offset - pageSize)}>Назад</button>
        <span>Группы {offset + 1}–{Math.min(offset + pageSize, progress.groups)} из {progress.groups}</span>
        <button type="button" disabled={offset + pageSize >= progress.groups} onClick={() => turnPage(offset + pageSize)}>Далее</button>
      </nav>}
    </div>

    {comparison && <DuplicateComparison pair={comparison.pair} size={comparison.group.size}
      onClose={() => {
        setComparison(null);
        requestAnimationFrame(() => comparisonOpener.current?.focus());
      }} onRecycle={recycle}/>}
    {photo && <Viewer photo={photo} singlePhoto
      query={{search: '', favorite_only: false, oldest_first: false, root_id: null, group_similar: false}}
      onClose={() => setPhoto(null)} onChanged={onPhotoChanged} onError={setError}/>}
  </section>;
}
