import {useEffect,useMemo,useRef,useState} from 'react';
import type {CSSProperties} from 'react';
import {getCurrentWindow} from '@tauri-apps/api/window';
import {useVirtualizer} from '@tanstack/react-virtual';
import {Film,FolderOpen,Heart,Maximize,Minimize,RefreshCw,ExternalLink,Play,Pause,Volume2,VolumeX,MoreHorizontal} from 'lucide-react';
import Dialog from './Dialog';
import {assetUrl,fileName,formatBytes,readableError} from './api';
import type {Root} from './api';
import {videoApi,durationLabel} from './video-api';
import type {NativeControl,Video,VideoDay,VideoQuery} from './video-api';
import './videos.css';

function physicalBounds(surface:HTMLElement){
  const box=surface.getBoundingClientRect();
  const scale=window.devicePixelRatio;
  const x=Math.ceil(box.left*scale),y=Math.ceil(box.top*scale);
  return {x,y,width:Math.floor(box.right*scale)-x,height:Math.floor(box.bottom*scale)-y};
}

function sliderFill(level: number): CSSProperties {
  const percent = level * 100;
  // The thumb center travels over the track width minus the 13 px thumb.
  const stop = level > 0 && level < 1
    ? `calc(${percent}% + ${(0.5 - level) * 13}px)`
    : `${percent}%`;
  return {'--video-level': stop} as CSSProperties;
}

// Bound native requests as well as DOM. Unmounted tiles leave the pending queue.
type Job={cancelled:boolean;run:()=>Promise<void>};
const jobs:Job[]=[];let running=0;
function drain(){while(running<2&&jobs.length){const job=jobs.shift()!;if(job.cancelled)continue;running++;void job.run().finally(()=>{running--;drain();});}}
function Tile({video,onOpen}:{video:Video;onOpen:(v:Video)=>void}){
  const [poster,setPoster]=useState<string|null>(null),[details,setDetails]=useState(video.details),[issue,setIssue]=useState('');
  useEffect(()=>{let active=true;setPoster(null);setIssue('');setDetails(video.details);const job:Job={cancelled:false,run:async()=>{try{const p=await videoApi.preview(video.id);if(active){setPoster(p.poster);setDetails(p.details);setIssue(p.details.poster_issue??'');}}catch(e){if(active)setIssue(readableError(e));}}};jobs.push(job);drain();return()=>{active=false;job.cancelled=true;};},[video.id,video.content_revision]);
  return <article className="video-card" data-video-id={video.id}>
    <button type="button" className="video-open" title={`Смотреть ${fileName(video.path)}`} onClick={()=>onOpen({...video,details})}>
      <span className="video-picture">{poster?<img src={assetUrl(poster)} alt="" width={512} height={288} onError={()=>{setPoster(null);setIssue('Постер недоступен');}}/>:<span className="video-placeholder"><Film size={28}/><span>{issue?'Постер недоступен':'Готовим постер…'}</span></span>}<span className="video-duration">{details?.duration_ms!=null?durationLabel(details.duration_ms):'—:—'}</span></span>
      <span className="video-filename" title={video.path}>{fileName(video.path)}</span>
      <span className="video-caption">({formatBytes(video.size_bytes)}){video.favorite?' · Избранное':''}</span>
    </button>
  </article>;
}
function Player({video,onClose,onChanged}:{video:Video;onClose:()=>void;onChanged:()=>void}){
  const ref=useRef<HTMLVideoElement>(null),frame=useRef<HTMLDivElement>(null);
  const [source,setSource]=useState(''),[failure,setFailure]=useState(''),[error,setError]=useState(''),[favorite,setFavorite]=useState(video.favorite),[busy,setBusy]=useState(false),[ready,setReady]=useState(false),[full,setFull]=useState(false),[fullBusy,setFullBusy]=useState(false),[streaming,setStreaming]=useState(false),[playing,setPlaying]=useState(false),[position,setPosition]=useState(0),[duration,setDuration]=useState(0),[volume,setVolume]=useState(1),[visible,setVisible]=useState(true),[menu,setMenu]=useState(false);
  const fallbackStarted=useRef(false),streamOffset=useRef(0),streamRequest=useRef(0),switchingSource=useRef(false);
  const [nativeKey,setNativeKey]=useState<string|null>(null);
  const nativeSurface=useRef<HTMLDivElement>(null),nativeAttempted=useRef(false);
  const sound=useRef(1),dragging=useRef(false);
  const fullOperation=useRef<Promise<void>|null>(null),enteredFull=useRef(false),mounted=useRef(true),hideTimer=useRef<ReturnType<typeof setTimeout>|null>(null);
  useEffect(()=>{mounted.current=true;return()=>{mounted.current=false;void videoApi.cancelFallback(video.id);if(enteredFull.current)void getCurrentWindow().setFullscreen(false).catch(()=>{});};},[video.id]);
  useEffect(()=>()=>{if(hideTimer.current)clearTimeout(hideTimer.current);},[]);
  useEffect(()=>{if(hideTimer.current)clearTimeout(hideTimer.current);if(playing&&!menu)hideTimer.current=setTimeout(()=>setVisible(false),2600);else setVisible(true);},[playing,menu]);
  function showControls(){setVisible(true);if(hideTimer.current)clearTimeout(hideTimer.current);if(playing&&!menu)hideTimer.current=setTimeout(()=>setVisible(false),2600);}
  function fallback(startSeconds=0,restart=false){if(fallbackStarted.current&&!restart)return;const request=++streamRequest.current;switchingSource.current=true;fallbackStarted.current=true;streamOffset.current=startSeconds;setPosition(startSeconds);setSource('');setReady(false);setFailure('');setStreaming(true);void videoApi.fallback(video.id,startSeconds).then(url=>{if(mounted.current&&request===streamRequest.current)setSource(url);}).catch(e=>{if(mounted.current&&request===streamRequest.current){setStreaming(false);setFailure(`Не удалось открыть видеопоток: ${readableError(e)}`);}});}
  function useOriginalEngine(){
    if(nativeAttempted.current)return;
    nativeAttempted.current=true;
    ref.current?.pause();
    setSource('');
    setReady(false);
    setPlaying(false);
    setNativeKey(crypto.randomUUID());
  }
  useEffect(()=>{
    if(!source || ready || fallbackStarted.current)return;
    const timer=setTimeout(useOriginalEngine,3000);
    return ()=>clearTimeout(timer);
  },[source,ready]);
  useEffect(()=>{
    if(!nativeKey)return;
    let active=true;
    let timer:ReturnType<typeof setTimeout>;
    const surface=nativeSurface.current;
    const started=videoApi.startNative(video.id,nativeKey,sound.current,surface&&physicalBounds(surface));
    const stop=()=>videoApi.stopNative(nativeKey).catch(()=>{});
    const fail=()=>{
      if(!active)return;
      active=false;
      void stop();
      setNativeKey(null);
      setPlaying(false);
      fallback();
    };
    const poll=async()=>{
      try{
        const status=await videoApi.nativeStatus(nativeKey);
        if(!active)return;
        if(status.error){fail();return;}
        setReady(status.ready);
        setPlaying(status.playing);
        setDuration(status.duration);
        if(!dragging.current)setPosition(status.position);
        timer=setTimeout(()=>void poll(),100);
      }catch{fail();}
    };
    void started.then(()=>{if(active)void poll();},fail);
    return ()=>{
      active=false;
      clearTimeout(timer);
      void started.then(stop,()=>{});
    };
  },[nativeKey,video.id]);
  useEffect(()=>{
    const surface=nativeSurface.current;
    if(!nativeKey || !surface || !ready)return;
    const update=()=>{
      const bounds=menu || error || document.hidden ? null : physicalBounds(surface);
      void videoApi.nativeBounds(nativeKey,bounds).catch(()=>{});
    };
    const observer=new ResizeObserver(update);
    observer.observe(surface);
    window.addEventListener('resize',update);
    window.addEventListener('scroll',update,true);
    document.addEventListener('visibilitychange',update);
    update();
    return ()=>{
      observer.disconnect();
      window.removeEventListener('resize',update);
      window.removeEventListener('scroll',update,true);
      document.removeEventListener('visibilitychange',update);
    };
  },[nativeKey,ready,menu,error,full]);
  async function fullscreen(){if(fullOperation.current)return;setFullBusy(true);setError('');const operation=(async()=>{const value=!(await getCurrentWindow().isFullscreen());await getCurrentWindow().setFullscreen(value);if(!mounted.current&&value){await getCurrentWindow().setFullscreen(false);return;}enteredFull.current=value;setFull(value);})();fullOperation.current=operation;try{await operation;}catch(e){setError(readableError(e));}finally{fullOperation.current=null;setFullBusy(false);}}
  async function close(){try{await fullOperation.current?.catch(()=>{});if(enteredFull.current){await getCurrentWindow().setFullscreen(false);enteredFull.current=false;}onClose();}catch(e){setError(readableError(e));}}
  useEffect(()=>{let active=true;videoApi.source(video.id).then(p=>{if(active)setSource(assetUrl(p));}).catch(e=>{if(active)setFailure(readableError(e));});return()=>{active=false;};},[video.id]);
  useEffect(()=>{
    if(!source.startsWith('http://127.0.0.1:'))return;
    const node=ref.current;if(!node)return;
    const controller=new AbortController();const media=new MediaSource();const objectUrl=URL.createObjectURL(media);
    node.src=objectUrl;
    const open=async()=>{
      try{
        const buffer=media.addSourceBuffer('video/mp4; codecs="avc1.42E01F, mp4a.40.2"');
        media.duration=(video.details?.duration_ms??0)/1000;
        const response=await fetch(source,{signal:controller.signal});if(!response.ok||!response.body)throw new Error(`HTTP ${response.status}`);
        const reader=response.body.getReader();let received=0;
        while(true){
          const {done,value}=await reader.read();if(done)break;
          received+=value.byteLength;
          await new Promise<void>((resolve,reject)=>{
            const finish=()=>{buffer.removeEventListener('error',fail);resolve();};
            const fail=()=>{buffer.removeEventListener('updateend',finish);reject(new Error('Ошибка декодирования сегмента'));};
            buffer.addEventListener('updateend',finish,{once:true});buffer.addEventListener('error',fail,{once:true});
            try{buffer.appendBuffer(value);}catch(e){buffer.removeEventListener('updateend',finish);buffer.removeEventListener('error',fail);reject(e);}
          });
        }
        if(received<1024)throw new Error('Декодер не выдал видеокадры.');
        if(media.readyState==='open')media.endOfStream();
        setTimeout(()=>{if(!controller.signal.aborted&&mounted.current&&node.videoWidth===0)setFailure('Декодер не выдал видеокадры этого ролика.');},2000);
      }catch(e){if(!controller.signal.aborted&&mounted.current)setFailure(`Не удалось воспроизвести видеопоток: ${e instanceof Error?e.message:readableError(e)}`);}
    };
    media.addEventListener('sourceopen',()=>void open(),{once:true});
    return()=>{controller.abort();node.pause();node.removeAttribute('src');URL.revokeObjectURL(objectUrl);};
  },[source,video.details?.duration_ms]);
  useEffect(()=>()=>{const node=ref.current;if(node){node.pause();node.removeAttribute('src');node.load();}},[]);
  function controlNative(control:NativeControl){
    if(nativeKey)void videoApi.controlNative(nativeKey,control).catch(e=>{if(mounted.current)setError(readableError(e));});
  }
  function toggle(){const v=ref.current;if(nativeKey)controlNative({type:'toggle'});else if(v?.paused)void v.play().catch(e=>setError(readableError(e)));else v?.pause();showControls();}
  function seek(value:number){const v=ref.current;if(nativeKey)controlNative({type:'seek',value});else if(fallbackStarted.current){fallback(Math.max(0,Math.min(value,Math.max(0,duration-0.1))),true);}else if(v&&Number.isFinite(v.duration))v.currentTime=value;setPosition(value);showControls();}
  function setSound(value:number){const v=ref.current;if(v){v.volume=value;v.muted=value===0;}sound.current=value;if(nativeKey)controlNative({type:'volume',value});setVolume(value);showControls();}
  async function action(kind:'favorite'|'reveal'|'open'){setError('');setBusy(true);try{await videoApi.action(video.id,kind,kind==='favorite'?!favorite:null);if(kind==='favorite'){setFavorite(!favorite);onChanged();}}catch(e){setError(readableError(e));}finally{setBusy(false);}}
  const d=video.details;
  const seekMax = Number.isFinite(duration) ? Math.max(0, duration) : 0;
  const seekPosition = Number.isFinite(position) ? Math.max(0, Math.min(position, seekMax)) : 0;
  return <Dialog title={fileName(video.path)} onClose={()=>void close()} className={`video-dialog ${full?'video-is-fullscreen':''} ${nativeKey?'video-native':''} ${visible||!playing?'video-controls-visible':''}`}>
    <div className="video-player-frame" ref={frame} tabIndex={0} onPointerMove={showControls} onPointerDown={showControls} onFocusCapture={showControls} onKeyUpCapture={event=>{if(event.target===ref.current&&[' ','ArrowLeft','ArrowRight'].includes(event.key)){event.preventDefault();event.stopPropagation();}}} onKeyDownCapture={event=>{
      const v=ref.current;if(!ready)return;
      const target=event.target as HTMLElement;
      if(target!==v&&target!==frame.current)return;
      if(event.key===' '){event.preventDefault();event.stopPropagation();toggle();}
      if(event.key==='ArrowLeft'||event.key==='ArrowRight'){event.preventDefault();event.stopPropagation();seek(Math.max(0,Math.min(duration,position+(event.key==='ArrowRight'?5:-5))));}
      if(event.key==='f'||event.key==='F'){event.preventDefault();void fullscreen();}
    }}>
      {source&&!failure&&<video ref={ref} src={source.startsWith('http://127.0.0.1:')?undefined:source} preload="auto" playsInline tabIndex={0} aria-label="Видеоплеер" onLoadedMetadata={event=>{switchingSource.current=false;if(!fallbackStarted.current)setDuration(event.currentTarget.duration);}} onTimeUpdate={event=>setPosition(streamOffset.current+event.currentTarget.currentTime)} onDurationChange={event=>{if(!fallbackStarted.current)setDuration(event.currentTarget.duration);}} onPlay={()=>{setPlaying(true);showControls();}} onPause={()=>{setPlaying(false);setVisible(true);}} onLoadedData={event=>{if(event.currentTarget.videoWidth===0||event.currentTarget.videoHeight===0){if(fallbackStarted.current)setFailure('Не удалось декодировать видеокадры этого ролика.');else useOriginalEngine();}else{event.currentTarget.volume=sound.current;event.currentTarget.muted=sound.current===0;setReady(true);setStreaming(false);if(fallbackStarted.current)setDuration((video.details?.duration_ms??0)/1000);void event.currentTarget.play().catch(()=>{});}}} onPlaying={event=>{if(event.currentTarget.videoWidth===0){if(fallbackStarted.current)setFailure('Видео воспроизводится без изображения.');else useOriginalEngine();}}} onError={event=>{if(switchingSource.current||!event.currentTarget.currentSrc)return;if(fallbackStarted.current)setFailure('Не удалось воспроизвести видеопоток.');else useOriginalEngine();}} />}
      {nativeKey&&<div className="video-native-surface" ref={nativeSurface} data-session={nativeKey} role="img" aria-label="Видеокадр"/>}
      {failure?<div className="video-playback-error" role="status"><Film size={40}/><h3>Встроенный просмотр недоступен</h3><p>{failure}</p><button type="button" disabled={busy} onClick={()=>void action('open')}><ExternalLink size={18}/>Открыть в системе</button></div>:!ready&&<p className="video-player-loading" role="status">{streaming?'Открываем видеопоток…':'Открываем видео…'}</p>}
      <div className="video-top-actions"><details className="video-more" open={menu} onToggle={event=>setMenu(event.currentTarget.open)}><summary aria-label="Сведения и действия" title="Сведения и действия"><MoreHorizontal size={20}/></summary><div className="video-more-content"><p>{durationLabel(d?.duration_ms)} · {formatBytes(video.size_bytes)}{d?.width&&d?.height?` · ${d.width} × ${d.height}`:''}{d?.frame_rate?` · ${d.frame_rate.toLocaleString('ru-RU')} кадр/с`:''}</p>{d?.taken_at&&<p>Дата из метаданных: {d.taken_at.replace('T',' ').replace('Z',' UTC')}{d.camera?` · ${d.camera}`:''}</p>}{d?.issue&&<p>{d.issue}</p>}<div className="video-player-actions"><button type="button" disabled={busy} aria-pressed={favorite} onClick={()=>void action('favorite')}><Heart size={18} fill={favorite?'currentColor':'none'}/>{favorite?'Убрать из избранного':'В избранное'}</button><button type="button" disabled={busy} onClick={()=>void action('open')}><ExternalLink size={18}/>Открыть в системе</button><button type="button" disabled={busy} onClick={()=>void action('reveal')}><FolderOpen size={18}/>Показать в Проводнике</button></div></div></details><button type="button" className="video-close" aria-label="Закрыть видео" onClick={()=>void close()}>×</button></div>
      <div className="video-island" role="group" aria-label="Управление видео">
        <button type="button" aria-label={playing ? 'Пауза' : 'Воспроизвести'} disabled={!ready} onClick={toggle}>
          {playing ? <Pause size={20}/> : <Play size={20}/>}
        </button>
        <span className="video-time">{Number.isFinite(position) ? durationLabel(position * 1000) : '0:00'}</span>
        <input
          type="range" min="0" max={seekMax} step="0.1" value={seekPosition}
          style={sliderFill(seekMax ? seekPosition / seekMax : 0)}
          disabled={!ready || seekMax <= 0} aria-label="Перемотка"
          onChange={event=>{
            const value = Number(event.currentTarget.value);
            if (fallbackStarted.current || dragging.current) setPosition(value);
            else seek(value);
          }}
          onPointerDown={()=>{dragging.current=Boolean(nativeKey);}}
          onPointerCancel={()=>{dragging.current=false;}}
          onPointerUp={event=>{if (fallbackStarted.current || dragging.current) seek(Number(event.currentTarget.value));dragging.current=false;}}
          onKeyUp={event=>{
            if (fallbackStarted.current && ['ArrowLeft','ArrowRight','ArrowUp','ArrowDown','Home','End','PageUp','PageDown'].includes(event.key)) {
              seek(Number(event.currentTarget.value));
            }
          }}
        />
        <span className="video-time">{Number.isFinite(duration) ? durationLabel(duration * 1000) : '—:—'}</span>
        <button type="button" aria-label={volume === 0 ? 'Включить звук' : 'Выключить звук'} onClick={()=>setSound(volume === 0 ? 1 : 0)}>
          {volume === 0 ? <VolumeX size={18}/> : <Volume2 size={18}/>}
        </button>
        <input
          className="video-volume" type="range" min="0" max="1" step="0.05" value={volume}
          style={sliderFill(volume)} aria-label="Громкость" onChange={event=>setSound(Number(event.currentTarget.value))}
        />
        <button type="button" aria-label={full ? 'Выйти из полного экрана' : 'Полный экран'} disabled={fullBusy} onClick={()=>void fullscreen()}>
          {full ? <Minimize size={18}/> : <Maximize size={18}/>}
        </button>
      </div>
    </div>
    {error&&<p className="video-player-action-error" role="alert">{error}</p>}
  </Dialog>;
}

export default function Videos({roots,revision,search,scanning,onRefresh,onAddFolder}:{roots:Root[];revision:number;search:string;scanning:boolean;onRefresh:()=>void;onAddFolder:()=>void}){
  const [duration,setDuration]=useState(''),[size,setSize]=useState(''),[root,setRoot]=useState(''),[oldest,setOldest]=useState(false),[favorite,setFavorite]=useState(false),[reload,setReload]=useState(0);
  const [opened,setOpened]=useState<Video|null>(null),[pages,setPages]=useState(new Map<number,Video[]>()),[groups,setGroups]=useState<VideoDay[]>([]),[total,setTotal]=useState(0),[loading,setLoading]=useState(true),[failure,setFailure]=useState(''),[width,setWidth]=useState(1000);
  const scroller=useRef<HTMLDivElement>(null),generation=useRef(0),pending=useRef(new Set<number>()),lastQuery=useRef<string|null>(null);
  const query:VideoQuery={search,root_id:root?Number(root):null,duration,size,oldest_first:oldest,favorite_only:favorite};
  const key=JSON.stringify(query),qref=useRef(query);qref.current=query;
  const columns=Math.max(1,Math.floor((width+8)/238)),height=Math.floor((width-(columns-1)*8)/columns*9/16)+70;
  const layout=useMemo(()=>{let rows=0,offset=0;return {days:groups.map(g=>{const d={...g,row:rows,offset};rows+=1+Math.ceil(g.count/columns);offset+=g.count;return d;}),get rows(){return rows;}};},[groups,columns]);
  function groupAt(index:number){let lo=0,hi=layout.days.length-1;while(lo<hi){const mid=Math.ceil((lo+hi)/2);if(layout.days[mid].row<=index)lo=mid;else hi=mid-1;}return layout.days[lo];}
  const virtual=useVirtualizer({count:layout.rows,getScrollElement:()=>scroller.current,estimateSize:i=>groupAt(i)?.row===i?36:height,overscan:2});
  const rows=virtual.getVirtualItems(),wanted=new Set<number>();
  for(const row of rows){const g=groupAt(row.index);if(!g||g.row===row.index)continue;const offset=g.offset+(row.index-g.row-1)*columns;for(let i=offset;i<Math.min(offset+columns,g.offset+g.count);i++)wanted.add(Math.floor(i/100));}
  const range=[...wanted].join(',');
  useEffect(()=>{const node=scroller.current;if(!node)return;const observer=new ResizeObserver(e=>setWidth(e[0].contentRect.width));observer.observe(node);return()=>observer.disconnect();},[]);
  useEffect(()=>{virtual.measure();},[height,layout,virtual]);
  useEffect(()=>{
    const version=++generation.current;
    const queryKey=`${key}:${reload}`;
    const reset=lastQuery.current!==queryKey;
    lastQuery.current=queryKey;
    pending.current=new Set();
    setFailure('');
    if(reset){
      setLoading(true);setPages(new Map());setGroups([]);
      scroller.current?.scrollTo({top:0});
    }
    // Scan progress changes revision repeatedly. Refresh the visible pages without
    // replacing the canvas or moving the user's scroll position.
    const visiblePages=reset?[]:[...wanted].filter(page=>page!==0);
    const currentQuery=qref.current;
    void videoApi.list(currentQuery).then(async first=>{
      const loaded=await Promise.all(visiblePages.map(async page=>[page,(await videoApi.list(currentQuery,page*100)).items] as const));
      if(version!==generation.current)return;
      setTotal(first.total);
      setPages(new Map([[0,first.items],...loaded]));
      setGroups(old=>JSON.stringify(old)===JSON.stringify(first.groups)?old:first.groups);
      setLoading(false);
    }).catch(e=>{if(version===generation.current){setFailure(readableError(e));setLoading(false);}});
    return()=>{generation.current++;};
  },[key,revision,reload]);
  useEffect(()=>{if(loading||failure)return;const version=generation.current;for(const page of wanted){if(pages.has(page)||pending.current.has(page))continue;pending.current.add(page);videoApi.list(qref.current,page*100).then(p=>{if(version!==generation.current)return;pending.current.delete(page);setPages(old=>{const next=new Map(old);next.set(page,p.items);for(const id of next.keys()){if(next.size<=8)break;if(!wanted.has(id))next.delete(id);}return next;});}).catch(e=>{if(version===generation.current){pending.current.delete(page);setFailure(readableError(e));}});}},[range,loading,failure,key,revision,reload,pages]);
  return <section className="videos-page" aria-label="Раздел Видео">
    <div className="page-heading"><h1>Видео</h1><span aria-live="polite">{total.toLocaleString('ru-RU')} видео</span><button type="button" className="icon-button refresh-button" aria-label="Обновить видео из подключённых папок" disabled={scanning||!roots.length} onClick={onRefresh}><RefreshCw size={19}/></button></div>
    <p className="video-section-note">MP4, MOV, M4V, MKV из подключённых папок. Обновление папок ищет новые ролики и повторяет попытку получить кадры для видео без постера. Воспроизведение зависит от кодека.</p>
    <div className="video-filters">
      <label>Папка<select aria-label="Папка" value={root} onChange={e=>setRoot(e.target.value)}><option value="">Все папки</option>{roots.map(r=><option value={r.id} key={r.id}>{fileName(r.path)}</option>)}</select></label>
      <label>Длительность<select aria-label="Длительность" value={duration} onChange={e=>setDuration(e.target.value)}><option value="">Любая</option><option value="short">Короткие · до 1 мин</option><option value="medium">Средние · 1–5 мин</option><option value="long">Длинные · более 5 мин</option><option value="unknown">Неизвестная</option></select></label>
      <label>Размер<select aria-label="Размер" value={size} onChange={e=>setSize(e.target.value)}><option value="">Любой</option><option value="small">До 100 МБ</option><option value="medium">100 МБ – 1 ГБ</option><option value="large">Более 1 ГБ</option></select></label>
      <label>Порядок<select aria-label="Порядок" value={oldest?'old':'new'} onChange={e=>setOldest(e.target.value==='old')}><option value="new">Сначала новые</option><option value="old">Сначала старые</option></select></label>
      <label className="video-favorite-filter"><input type="checkbox" checked={favorite} onChange={e=>setFavorite(e.target.checked)}/>Только избранное</label>
      {(duration||size||root||favorite)&&<button type="button" onClick={()=>{setDuration('');setSize('');setRoot('');setFavorite(false);}}>Сбросить фильтры</button>}
    </div>
    <div ref={scroller} className="video-scroll" aria-label="Список видео" aria-busy={loading} data-cache-pages={pages.size} tabIndex={-1}>
      {loading?<div className="empty-state" role="status">Загружаем видео…</div>:failure?<div className="empty-state" role="alert"><h2>Не удалось загрузить видео</h2><p>{failure}</p><button type="button" onClick={()=>setReload(n=>n+1)}>Повторить</button></div>:total===0?<div className="empty-state"><Film size={42}/><h2>Видео пока нет</h2><p>{search||duration||size||root||favorite?'Измените условия поиска.':'Добавьте папку с роликами или обновите уже подключённые папки.'}</p>{!roots.length&&<button type="button" onClick={onAddFolder}>Добавить папку</button>}</div>:<div className="video-canvas" style={{height:virtual.getTotalSize()}}>
        {rows.map(row=>{const g=groupAt(row.index);if(!g)return null;if(g.row===row.index)return <h2 key={row.key} className="video-day" style={{transform:`translateY(${row.start}px)`}}>{g.day?new Intl.DateTimeFormat('ru-RU',{dateStyle:'long',timeZone:'UTC'}).format(new Date(`${g.day}T12:00:00Z`)):'Дата съёмки неизвестна'}<small>{g.count.toLocaleString('ru-RU')} видео</small></h2>;
          const start=g.offset+(row.index-g.row-1)*columns;return <div key={row.key} className="video-row" data-day={g.day??'unknown'} style={{height,transform:`translateY(${row.start}px)`,gridTemplateColumns:`repeat(${columns},minmax(0,1fr))`}}>{Array.from({length:Math.min(columns,g.count+g.offset-start)},(_,col)=>{const i=start+col,v=pages.get(Math.floor(i/100))?.[i%100];return v?<Tile key={`${v.id}:${v.content_revision}`} video={v} onOpen={setOpened}/>:<div key={i} className="video-placeholder" aria-hidden="true"/>;})}</div>;})}
      </div>}
    </div>
    {opened&&<Player video={opened} onClose={()=>setOpened(null)} onChanged={()=>setReload(n=>n+1)}/>}
  </section>;
}
