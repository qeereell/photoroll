import {useEffect, useRef, useState} from 'react';
import {Check, ImageOff, Minus, Plus, Trash2} from 'lucide-react';
import {api, assetUrl, readableError} from './api';
import type {Preview} from './api';

export type DuplicateMember = {id: number; revision: number; path: string; modified_ms: number | null};

const warning = 'Файл будет физически удалён из исходной папки и перемещён в корзину Windows';
const space = 'Место на диске может освободиться после очистки корзины.';
const number = new Intl.NumberFormat('ru-RU');
const date = new Intl.DateTimeFormat('ru-RU', {dateStyle: 'medium', timeStyle: 'short'});

function useComparisonPreview(member: DuplicateMember) {
  const [preview, setPreview] = useState<Preview | null>(null);
  const [failed, setFailed] = useState(false);
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    let active = true;
    void api.preview(member.id, 2048).then(async preview => {
      const photo = await api.photo(member.id);
      if (!active) return;
      if (photo.content_revision !== member.revision) setFailed(true);
      else setPreview(preview);
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [member.id, member.revision]);
  return {preview, failed, ready: loaded && !failed, setLoaded, setFailed};
}

export default function DuplicateComparison({pair, size, onClose, onRecycle}: {
  pair: [DuplicateMember, DuplicateMember];
  size: number;
  onClose: () => void;
  onRecycle: (keepId: number, recycleId: number) => Promise<void>;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);
  const proceed = useRef<HTMLButtonElement>(null);
  const confirmTitle = useRef<HTMLHeadingElement>(null);
  const [zoom, setZoom] = useState(1);
  const [keep, setKeep] = useState<0 | 1 | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  const left = useComparisonPreview(pair[0]);
  const right = useComparisonPreview(pair[1]);
  const ready = left.ready && right.ready;
  const target = keep === null ? null : pair[1 - keep];

  useEffect(() => {
    const node = dialog.current;
    node?.showModal();
    closeButton.current?.focus();
    return () => node?.close();
  }, []);

  useEffect(() => {
    if (confirming && pending) confirmTitle.current?.focus();
    else if (confirming) cancel.current?.focus();
  }, [confirming, pending]);

  function back() {
    setConfirming(false);
    setError('');
    requestAnimationFrame(() => proceed.current?.focus());
  }

  function close() {
    dialog.current?.close();
    onClose();
  }

  async function submit() {
    if (pending || keep === null || !target || !ready) return;
    setPending(true);
    setError('');
    try {
      await onRecycle(pair[keep].id, target.id);
    } catch (e) {
      setError(readableError(e));
      setPending(false);
    }
  }

  return <dialog ref={dialog} className={confirming ? 'duplicate-dialog is-confirming' : 'duplicate-dialog'} aria-labelledby="duplicate-comparison-title"
    aria-describedby="duplicate-warning" onCancel={event => {
      event.preventDefault();
      if (!pending) {
        if (confirming) back();
        else close();
      }
    }}>
    {confirming && target ? <>
      <header className="duplicate-dialog-header">
        <h2 id="duplicate-comparison-title" tabIndex={-1} ref={confirmTitle}>Отправить файл в корзину Windows?</h2>
      </header>
      <p className="duplicate-warning" id="duplicate-warning"><strong>{warning}.</strong> {space}</p>
      <dl className="duplicate-details duplicate-dialog-body">
        <dt>В корзину</dt><dd>1 файл · {number.format(size)} Б</dd>
        <dt>Исходный путь</dt><dd>{target.path}</dd>
      </dl>
      {error && <p className="duplicate-error" role="alert">{error}</p>}
      {pending && <p role="status">Проверяем файлы и отправляем копию в корзину…</p>}
      <footer className="duplicate-dialog-actions">
        <button type="button" ref={cancel} disabled={pending} onClick={back}>Отмена</button>
        <button type="button" disabled={pending} className="duplicate-destructive" onClick={() => void submit()}>
          <Trash2 size={17} aria-hidden="true"/>Отправить 1 файл в корзину
        </button>
      </footer>
    </> : <>
      <header className="duplicate-dialog-header">
        <h2 id="duplicate-comparison-title">Сравнение точных копий</h2>
        <button type="button" ref={closeButton} onClick={close}>Закрыть</button>
      </header>
      <div className="duplicate-dialog-body">
      <div className="duplicate-zoom" role="group" aria-label="Общий масштаб фотографий">
        <button type="button" aria-label="Уменьшить обе фотографии" onClick={() => setZoom(zoom - .5)} disabled={zoom === 1}>
          <Minus size={17} aria-hidden="true"/>
        </button>
        <button type="button" aria-label={`${zoom * 100}% — сбросить общий масштаб`} onClick={() => setZoom(1)}>{zoom * 100}%</button>
        <button type="button" aria-label="Увеличить обе фотографии" onClick={() => setZoom(zoom + .5)} disabled={zoom === 4}>
          <Plus size={17} aria-hidden="true"/>
        </button>
      </div>
      <div className="duplicate-pair">
        {[left, right].map(({preview, failed, setFailed, setLoaded}, i) => <section key={pair[i].id}
          aria-label={i === 0 ? 'Левая фотография' : 'Правая фотография'} className="duplicate-side">
          <div className="duplicate-comparison-image">
            {failed ? <span><ImageOff size={20} aria-hidden="true"/>Фото недоступно</span>
              : preview ? <img src={assetUrl(preview.path)} alt={i === 0 ? 'Левая копия' : 'Правая копия'}
                style={{transform: `scale(${zoom})`}} onLoad={() => setLoaded(true)} onError={() => setFailed(true)}/>
                : <span>Загрузка…</span>}
          </div>
          <dl className="duplicate-details">
            <dt>Путь</dt><dd>{pair[i].path}</dd>
            <dt>Размер</dt><dd>{number.format(size)} Б</dd>
            <dt>Разрешение</dt><dd>{preview ? `${number.format(preview.details.width)} × ${number.format(preview.details.height)}` : '—'}</dd>
            <dt>Изменён</dt><dd>{pair[i].modified_ms == null ? '—' : date.format(pair[i].modified_ms)}</dd>
          </dl>
          {keep !== null && <p className={keep === i ? 'duplicate-keep' : 'duplicate-remove'}>
            {keep === i ? <><Check size={17} aria-hidden="true"/>Останется в папке</>
              : <><Trash2 size={17} aria-hidden="true"/>Копия для корзины</>}
          </p>}
        </section>)}
      </div>
      </div>
      <p className="duplicate-warning" id="duplicate-warning"><strong>{warning}.</strong> {space}</p>
      <div className="duplicate-dialog-actions" role="group" aria-label="Какую копию оставить">
        <button type="button" aria-pressed={keep === 0} disabled={!ready} onClick={() => setKeep(0)}>Оставить левый</button>
        <button type="button" aria-pressed={keep === 1} disabled={!ready} onClick={() => setKeep(1)}>Оставить правый</button>
        <button type="button" onClick={close}>Оставить оба</button>
        <button type="button" ref={proceed} className="duplicate-destructive" disabled={!target || !ready}
          onClick={() => setConfirming(true)}><Trash2 size={17} aria-hidden="true"/>Проверить и подтвердить</button>
      </div>
    </>}
  </dialog>;
}
