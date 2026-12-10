import {useEffect,useRef,useState} from 'react';
import {Check,Clock,Folder,FolderPlus,Image as ImageIcon,Info,Pause,Play,Scan,Shield,Square,Users,X} from 'lucide-react';
import {api,fileName,readableError} from './api';
import type {FaceState,Progress,Root,ScanJob} from './api';

const nf=new Intl.NumberFormat('ru-RU');

const activeStatus=(status:string)=>['starting','running','pausing','paused','cancelling'].includes(status);

function formatEta(remaining:number,processed:number,elapsedMs:number):string|null{
  if(remaining<=0)return 'Завершено';
  if(processed<2||elapsedMs<800)return null;
  const msPerItem=elapsedMs/processed;
  const remainingMs=remaining*msPerItem;
  const totalSeconds=Math.round(remainingMs/1000);
  if(totalSeconds<60)return `~ ${Math.max(1,totalSeconds)} сек. осталось`;
  const totalMinutes=Math.round(totalSeconds/60);
  if(totalMinutes<60)return `~ ${totalMinutes} мин. осталось`;
  const hours=Math.floor(totalMinutes/60);
  const minutes=totalMinutes%60;
  return `~ ${hours} ч ${minutes?`${minutes} мин. `:''}осталось`;
}

export type ScanType='thumbs'|'faces'|'full'|'objects';

export interface ScanQueueProps {
  facesModel:{
    state:FaceState|null;
    error:string;
    pending:boolean;
    action:(value:'start'|'pause'|'resume'|'cancel')=>Promise<void>;
  };
  roots:Root[];
  scanning:boolean;
  paused:boolean;
  scanProgress:Progress|null;
  onAddFolder:()=>void;
  job:ScanJob|null;
  onStartScan:(paths:string[],mode:string,useCache:boolean)=>Promise<void>;
  onCancelScan?:()=>Promise<void>;
  onViewPeople?:()=>void;
  onError:(error:string)=>void;
}

export default function ScanQueue({
  facesModel,
  roots,
  job,
  scanning,
  paused,
  onAddFolder,
  onStartScan,
  onViewPeople,
  onError
}:ScanQueueProps){
  const {state,error,pending}=facesModel;
  const p=state?.progress;

  const knownIds=useRef(new Set(roots.map(r=>r.id)));
  const [selectedIds,setSelectedIds]=useState<Set<number>>(()=>new Set(roots.map(r=>r.id)));
  useEffect(()=>{
    setSelectedIds(prev=>{const next=new Set(prev);for(const r of roots)if(!knownIds.current.has(r.id))next.add(r.id);return next;});
    knownIds.current=new Set(roots.map(r=>r.id));
  },[roots]);
  const [cacheEnabled,setCacheEnabled]=useState(true);
  const [showResultsModal,setShowResultsModal]=useState(false);
  const [launching,setLaunching]=useState(false);
  const launchLock=useRef(false);
  const isFacesActive=!!p&&activeStatus(p.status);
  const isOverallActive=launching||scanning||(!job?.id&&isFacesActive);
  const isOverallPaused=paused;
  const completedMode=job?.status==='completed'?job.mode:null;
  const objectsJob=job?.mode==='objects';
  const runningLabels:Record<string,string>={discover:'Проверяем файлы…',videos:'Метаданные и постеры видео…',faces:'Анализ лиц…',objects:'Распознаём объекты и сцены…',media:'Миниатюры и EXIF…'};
  const labels:Record<string,string>={starting:'Готовим очередь…',running:runningLabels[job?.stage||''],paused:'Сканирование на паузе',cancelling:'Останавливаем сканирование…',cancelled:'Сканирование остановлено',partial:'Обработано с ошибками — проверьте замечания',failed:'Не удалось завершить сканирование',completed:objectsJob?'Анализ объектов и сцен завершён':job?.mode==='thumbs'?'Миниатюры и EXIF обновлены':'Сканирование завершено'};
  const statusText=launching?'Запускаем…':labels[job?.status||'']||'Готово к запуску';
  const selectedRoots=roots.filter(r=>selectedIds.has(r.id));
  const isFacesCurrentMode=job?.stage==='faces';
  const totalCount=job?.stage==='videos'?job.video_total:job?.total||0;
  const processedCount=job?.stage==='videos'?job.video_processed:job?.processed||0;
  const percent=totalCount?Math.min(100,Math.round(processedCount/totalCount*100)):0;
  const calculatedEta=formatEta(Math.max(0,totalCount-processedCount),processedCount,job?.elapsed_ms||0);
  const etaText=job?.stage==='discover'?null:isOverallPaused?'На паузе':calculatedEta;
  const displayedRoots=job?.id?roots.filter(r=>job.roots.some(j=>j.id===r.id)):selectedRoots;
  const folderRows=displayedRoots.map(folder=>{
    const actual=job?.roots.find(r=>r.id===folder.id);
    const total=actual?.total??folder.count;
    const count=actual?.processed||0;
    const errors=actual?.errors||0;
    const isDone=!!actual&&count===total&&!errors;
    const isCurrent=!!actual&&count<total&&isOverallActive;
    const rowPct=total?Math.round(count/total*100):0;
    return {folder:{...folder,count:total},count,isDone,isCurrent,rowPct,errors};
  });

  const toggleFolder=(id:number)=>{
    if(isOverallActive)return;
    setSelectedIds(prev=>{
      const next=new Set(prev);
      if(next.has(id)){
        next.delete(id);
      }else{
        next.add(id);
      }
      return next;
    });
  };

  const startScanMode=async(mode:ScanType)=>{
    if(!selectedRoots.length||isOverallActive||launchLock.current)return;
    launchLock.current=true;setLaunching(true);
    try{await onStartScan(selectedRoots.map(r=>r.path),mode,cacheEnabled);}
    catch(err){onError(readableError(err));}
    finally{launchLock.current=false;setLaunching(false);}
  };
  const handlePauseResume=async()=>{try{await api.control(isOverallPaused?'resume':'pause',job?.id);}catch(err){onError(readableError(err));}};
  const handleStop=async()=>{try{await api.control('cancel',job?.id);}catch(err){onError(readableError(err));}};

  return (
    <div className="scan-page" role="region" aria-label="Раздел сканирования и анализа фотографий">
      <header className="page-heading">
        <div>
          <h1>Очередь фото и видео</h1>
          <p>Подключённые папки: фотографии и видео учитываются отдельно.</p>
        </div>
        <span className="local-label" title="Все операции выполняются строго локально">
          <Shield size={16}/> На этом компьютере
        </span>
      </header>

      {state&&!state.assets.available&&(
        <div className="scan-missing-alert" role="alert">
          <h4>Компоненты анализа лиц не найдены</h4>
          <p>Обнаружение новых фотографий и миниатюр работает в обычном режиме. Для анализа лиц поместите папку face-assets рядом с приложением.</p>
          <details>
            <summary>Какие файлы отсутствуют ({state.assets.missing.length})</summary>
            <p className="file-path">{state.assets.directory}</p>
            <ul>{state.assets.missing.map(name=><li key={name}>{name}</li>)}</ul>
          </details>
        </div>
      )}

      {error&&(
        <div className="error-banner" role="alert" style={{position:'static',marginBottom:20}}>
          <span>{error}</span>
        </div>
      )}

      <div className="queue-layout">
        {/* Main Column */}
        <section className="queue-main">
          {/* Overall progress block */}
          <div className="queue-overall">
            <div>
              <span className={`scan-status-pill ${isOverallActive?(isOverallPaused?'paused':'running'):completedMode?'completed':'ready'}`}>
                <span className="status-dot"/>
                <span>{statusText}</span>
              </span>
              <div className="progress-numbers">
                <strong>
                  <span>{nf.format(processedCount)}</span>
                  <span className="light"> / {nf.format(totalCount)} {job?.stage==='videos'?'видео':'фото'}</span>
                </strong>
                <div className="progress-meta-right">
                  {isOverallActive&&etaText&&(
                    <span className="eta-badge" title="Примерное оставшееся время до окончания">
                      <Clock size={14}/> {etaText}
                    </span>
                  )}
                  <span className="percentage">{percent}%</span>
                </div>
              </div>
            </div>

            <div className="queue-progress-bar" role="progressbar" aria-label="Ход обработки фотографий" aria-valuenow={processedCount} aria-valuemin={0} aria-valuemax={totalCount}>
              <span className="queue-progress-fill" style={{width:`${percent}%`}}/>
            </div>

            <div className="actions scan-buttons-wrapper">
              {!isOverallActive?(
                <div className="scan-types">
                  <button
                    type="button"
                    className="scan-type-btn"
                    disabled={pending||!selectedRoots.length}
                    onClick={()=>void startScanMode('thumbs')}
                    title="Быстро проверить папки, считать EXIF и подготовить миниатюры"
                  >
                    <Scan size={16}/>
                    <span>Сканировать миниатюры и EXIF</span>
                  </button>

                  <button
                    type="button"
                    className="scan-type-btn"
                    disabled={pending||!selectedRoots.length||!state?.assets.available}
                    onClick={()=>void startScanMode('faces')}
                    title="Запустить локальное распознавание лиц для раздела «Люди»"
                  >
                    <Users size={16}/>
                    <span>Сканирование лиц</span>
                  </button>

                  <button
                    type="button"
                    className="scan-type-btn"
                    disabled={pending||!selectedRoots.length}
                    onClick={()=>void startScanMode('objects')}
                    title="Подготовить поиск по содержимому снимков"
                  >
                    <ImageIcon size={16}/>
                    <span>Объекты и сцены</span>
                  </button>

                  <button
                    type="button"
                    className="primary scan-type-btn"
                    disabled={pending||!selectedRoots.length||!state?.assets.available}
                    onClick={()=>void startScanMode('full')}
                    title="Сначала обновить миниатюры и метаданные, затем найти лица"
                  >
                    <Play size={16}/>
                    <span>Полное сканирование</span>
                  </button>
                </div>
              ):(
                <div className="scan-active-controls">
                  <button
                    type="button"
                    disabled={pending||job?.status==='cancelling'||['pausing','cancelling'].includes(p?.status||'')}
                    onClick={()=>void handlePauseResume()}
                  >
                    {isOverallPaused?<Play size={16}/>:<Pause size={16}/>} {isOverallPaused?'Продолжить':'Пауза'}
                  </button>
                  <button
                    type="button"
                    className="danger-outline"
                    disabled={pending||job?.status==='cancelling'||p?.status==='cancelling'}
                    onClick={()=>void handleStop()}
                  >
                    <Square size={16}/> Остановить
                  </button>
                </div>
              )}
            </div>
          </div>

          {/* Connected folders table */}
          <div className="table-title">
            <h2>{job?.id?'Папки задания':'Подключённые папки'}</h2>
            <span className="small">{displayedRoots.length} {job?.id?'в задании':'выбрано'}</span>
          </div>

          <div className="table-wrap">
            <table className="queue-table">
              <thead>
                <tr>
                  <th>Папка</th>
                  <th>Фото</th>
                  <th>Состояние</th>
                  <th>Обработано</th>
                </tr>
              </thead>
              <tbody>
                {folderRows.length?folderRows.map(({folder,count,isDone,isCurrent,rowPct,errors})=>(
                  <tr key={folder.id}>
                    <td>
                      <div className="queue-folder">
                        <span className="queue-folder-icon"><Folder size={18}/></span>
                        <div>
                          <strong>{fileName(folder.path)}</strong>
                          <small title={folder.path}>{folder.path}</small>
                        </div>
                      </div>
                    </td>
                    <td>{nf.format(folder.count)}</td>
                    <td>
                      <span className={`table-status ${isDone?'done':isCurrent?'current':''}`}>
                        {isDone?<Check size={14}/>:isCurrent?<Scan size={14}/>:<Clock size={14}/>}
                        {errors?'Ошибок: '+errors:isDone?'Готово':isCurrent?'В обработке':job?.status==='cancelled'?'Остановлено':'В очереди'}
                      </span>
                    </td>
                    <td>
                      <div className="row-progress">
                        <span>{nf.format(count)} / {nf.format(folder.count)}</span>
                        <div className="progress">
                          <span style={{width:`${rowPct}%`}}/>
                        </div>
                      </div>
                    </td>
                  </tr>
                )):(
                  <tr>
                    <td colSpan={4} style={{textAlign:'center',padding:'24px 16px',color:'var(--text-secondary)'}}>
                      <p style={{marginBottom:12}}>Папки не выбраны или ещё не подключены.</p>
                      <button type="button" disabled={isOverallActive} onClick={onAddFolder}><FolderPlus size={16}/> Добавить папку</button>
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>

          {/* Info hint */}
          <p className="hint">
            <Info size={16}/>
            <span>
              {isOverallActive
                ?'Пауза и остановка применяются после завершения текущего шага. Все готовые результаты сохраняются.'
                :objectsJob&&job?.processed
                ?`Снимков проанализировано: ${nf.format(job.analyzed)}. Использовано готовых результатов: ${nf.format(job.cached)}.`
                :completedMode
                ?'Сканирование завершено. При отмене или окончании вы можете свободно запустить любой другой тип сканирования.'
                :'Выберите папки и режим сканирования.'}
            </span>
          </p>

          {/* Issues accordion if any */}
          {!!job?.issues.length&&(
            <details className="face-issues" style={{marginTop:16}}>
              <summary>Последние замечания ({job.issues.length})</summary>
              <ul>{job.issues.map((iss,idx)=><li key={idx}>{iss}</li>)}</ul>
            </details>
          )}
        </section>

        {/* Right Settings Inspector Column */}
        <aside className="queue-settings">
          <div className="settings-panel">
            <div className="panel-title">
              <h2>Настройки запуска</h2>
              <span className="small">{isOverallActive?'Зафиксированы на время сканирования':'Следующий запуск'}</span>
            </div>

            <fieldset className="settings-fields" disabled={isOverallActive}>
              <legend className="sr-only">Настройки анализа</legend>

              <h3>Какие папки проверить</h3>
              <div className="folder-choices">
                {roots.map(root=>(
                  <label className="folder-choice" key={root.id}>
                    <input
                      type="checkbox"
                      checked={selectedIds.has(root.id)}
                      onChange={()=>toggleFolder(root.id)}
                      disabled={isOverallActive}
                    />
                    <span className="folder-ico"><Folder size={16}/></span>
                    <span className="folder-name">
                      <strong>{fileName(root.path)}</strong>
                      <small>{nf.format(root.count)} фото · {nf.format(root.video_count||0)} видео</small>
                    </span>
                  </label>
                ))}
              </div>

              <div className="settings-divider"/>

              <h3>Режим кэширования</h3>
              <label className="switch-row">
                <div>
                  <strong>Готовые результаты</strong>
                  <small>Пропускать неизменившиеся фото</small>
                </div>
                <input
                  className="switch"
                  type="checkbox"
                  checked={cacheEnabled}
                  onChange={e=>setCacheEnabled(e.target.checked)}
                  disabled={isOverallActive}
                  aria-label="Использовать готовые результаты"
                />
              </label>

              <div className="settings-divider"/>

              <h3>Справка по сканированию</h3>
              <div className="scan-modes-reference">
                <div className="mode-ref-item">
                  <strong><Scan size={14}/> Миниатюры и EXIF</strong>
                  <p>Быстрая проверка файлов, дат и создание 512px миниатюр для мгновенной прокрутки галереи.</p>
                </div>
                <div className="mode-ref-item">
                  <strong><Users size={14}/> Сканирование лиц</strong>
                  <p>Локальный нейросетевой поиск и распознавание лиц для раздела «Люди».</p>
                </div>
                <div className="mode-ref-item">
                  <strong><ImageIcon size={14}/> Объекты и сцены</strong>
                  <p>После анализа ищите в фотоленте по словам «собака», «кошка», «дерево», «небо».</p>
                </div>
                <div className="mode-ref-item">
                  <strong><Play size={14}/> Полное сканирование</strong>
                  <p>Последовательное обновление метаданных и последующий анализ всех лиц.</p>
                </div>
              </div>
            </fieldset>

            <div className="quiet-note">
              <Clock size={18}/>
              <span>
                Щадящий режим<br/>
                <small>Один снимок за раз</small>
              </span>
            </div>
          </div>

          {/* Stats 2x2 grid */}
          <dl className="stats two">
            {isFacesCurrentMode?(
              <>
                <div>
                  <dt>Обработано впервые</dt>
                  <dd>{nf.format(job?.analyzed||0)}</dd>
                </div>
                <div>
                  <dt>Из сохранённых</dt>
                  <dd>{nf.format(job?.cached||0)}</dd>
                </div>
                <div>
                  <dt>Кандидатов лиц</dt>
                  <dd>{nf.format(job?.faces||0)}</dd>
                </div>
                <div>
                  <dt>Ошибок (фото / лица / видео)</dt>
                  <dd>{nf.format(Math.max(0,(job?.media_errors||0)-(job?.video_errors||0)))} / {nf.format(job?.face_errors||0)} / {nf.format(job?.video_errors||0)}</dd>
                </div>
              </>
            ):(
              <>
                <div>
                  <dt>Проверено файлов</dt>
                  <dd>{nf.format(processedCount)}</dd>
                </div>
                <div>
                  <dt>Подготовлено</dt>
                  <dd>{nf.format(processedCount-(job?.cached||0)-(job?.errors||0))}</dd>
                </div>
                <div>
                  <dt>Из кэша</dt>
                  <dd>{nf.format(job?.cached||0)}</dd>
                </div>
                <div>
                  <dt>Ошибок</dt>
                  <dd>{nf.format(job?.errors||0)}</dd>
                </div>
              </>
            )}
          </dl>

          <div className="safety">
            <Shield size={16}/>
            <span>Локально на компьютере. Оригиналы остаются на месте.</span>
          </div>
        </aside>
      </div>

      {/* Completion dialog */}
      {showResultsModal&&(
        <div className="results-backdrop" style={{position:'fixed',inset:0,background:'var(--overlay)',display:'grid',placeItems:'center',zIndex:50}}>
          <div className="results-modal" role="dialog" aria-modal="true" aria-labelledby="results-title">
            <button type="button" className="icon-button compact" aria-label="Закрыть" style={{position:'absolute',right:12,top:12}} onClick={()=>setShowResultsModal(false)}>
              <X size={16}/>
            </button>
            <div className="result-emblem">
              <Check size={28}/>
            </div>
            <h2 id="results-title">Всё сохранено</h2>
            <p>Видео в выбранных папках: {nf.format(job?.video_total||0)}.<br/>Успешно обработано {nf.format(processedCount)} фотографий.<br/>Найдено {nf.format(job?.faces||0)} кандидатов лиц.</p>
            <div className="modal-actions">
              <button type="button" onClick={()=>setShowResultsModal(false)}>Закрыть</button>
              {onViewPeople&&<button type="button" className="primary" onClick={()=>{setShowResultsModal(false);onViewPeople();}}>Перейти в «Люди»</button>}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
