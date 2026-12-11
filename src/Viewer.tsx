import {useCallback,useEffect,useRef,useState} from 'react';
import type {CSSProperties} from 'react';
import {isTauri} from '@tauri-apps/api/core';
import {getCurrentWindow} from '@tauri-apps/api/window';
import {ChevronLeft,ChevronRight,Heart,Info,Maximize,Minimize,Minus,Plus,Users,X} from 'lucide-react';
import {api,assetUrl,fileName,readableError} from './api';
import type {Neighbors,Photo,Portrait,Query} from './api';
import {PhotoPeopleReview} from './PeopleReview';

type Props={revision?:number;singlePhoto?:boolean;photo:Photo;query:Omit<Query,'offset'|'limit'>;onClose:()=>void;onChanged:()=>void;onError:(message:string)=>void};
const nf=new Intl.NumberFormat('ru-RU');

export default function Viewer({photo:initialPhoto,query,revision=0,singlePhoto=false,onClose,onChanged}:Props){
  const [card,setCard]=useState(initialPhoto);
  const [portraitState,setPortraitState]=useState<{cardId:number;pair:Portrait|null;version:Photo|null}|null>(null);
  const portrait=portraitState?.cardId===card.id?portraitState.pair:null;
  const photo=(portraitState?.cardId===card.id?portraitState.version:null)??card;
  const [portraitBusy,setPortraitBusy]=useState(false);
  const [confirmUnlink,setConfirmUnlink]=useState(false);
  const rawPreview=/\.(cr2|nef|arw|dng)$/i.test(photo.path);
  const [image,setImage]=useState('');
  const [details,setDetails]=useState(initialPhoto.details);
  const [failure,setFailure]=useState('');
  const [actionError,setActionError]=useState('');
  const [zoom,setZoom]=useState(1);
  const [showInfo,setShowInfo]=useState(false);
  const [showFaces,setShowFaces]=useState(false);
  const [favorite,setFavorite]=useState(initialPhoto.favorite);
  const [favoriteBusy,setFavoriteBusy]=useState(false);
  const [original,setOriginal]=useState(false);
  const [isScreenshot,setIsScreenshot]=useState(false);

  useEffect(()=>{
    const fn = photo.path.toLowerCase();
    setIsScreenshot(!!query.screenshot_category || fn.includes('screenshot') || fn.includes('снимок экрана') || fn.includes('скриншот') || fn.includes('capture') || fn.endsWith('.png'));
  },[photo.id,photo.path,query.screenshot_category]);

  async function toggleScreenshot(){
    const next = !isScreenshot;
    setIsScreenshot(next);
    try{
      await api.screenshotAction(photo.id,next?'mark_as_screenshot':'mark_not_screenshot');
      neighborCache.current.clear();
      neighborRef.current=null;
      setNeighbors(null);
      setNeighborRevision(n=>n+1);
      onChanged();
    }catch(e){
      setIsScreenshot(!next);
      setActionError(readableError(e));
    }
  }
  const [fullscreen,setFullscreen]=useState(false);
  const [fullscreenBusy,setFullscreenBusy]=useState(false);
  const [controls,setControls]=useState(true);
  const [neighbors,setNeighbors]=useState<Neighbors|null>(null);
  const [viewport,setViewport]=useState({width:1,height:1});
  const [neighborRevision,setNeighborRevision]=useState(0);
  const dialog=useRef<HTMLDialogElement>(null);
  const stage=useRef<HTMLDivElement>(null);
  const mounted=useRef(true);
  const current=useRef(photo);current.current=photo;
  const activeCard=useRef(card.id);activeCard.current=card.id;
  const neighborRef=useRef<Neighbors|null>(null);
  const neighborCache=useRef(new Map<number,Neighbors>());
  const queryRef=useRef(query);queryRef.current=query;
  const queryKey=JSON.stringify([query,revision]);
  useEffect(()=>{neighborCache.current.clear();neighborRef.current=null;setNeighbors(null);},[queryKey]);
  const enteredFullscreen=useRef(false);
  const fullscreenRef=useRef(false);
  const fullscreenOperation=useRef<Promise<void>|null>(null);
  const closing=useRef(false);
  const hideTimer=useRef<ReturnType<typeof setTimeout>|null>(null);
  const wheelState=useRef({delta:0,lastEvent:0,lastStep:-Infinity});
  const previewRequest=useRef(0);

  useEffect(()=>{
    let active=true;
    setConfirmUnlink(false);
    api.portrait(card.id).then(pair=>{
      if(!active)return;
      const versions=[pair?.blurred,pair?.sharp];
      const version=versions.find(item=>item?.id===card.id)??pair?.blurred??pair?.sharp??null;
      setPortraitState({cardId:card.id,pair,version});
    }).catch(error=>{if(active&&card.portrait_other_id)setActionError(readableError(error));});
    return ()=>{active=false;};
  },[card]);

  const reveal=useCallback(()=>{
    setControls(true);
    if(hideTimer.current)clearTimeout(hideTimer.current);
    hideTimer.current=setTimeout(()=>setControls(false),1800);
  },[]);

  const setFull=useCallback(async(value:boolean)=>{
    if(isTauri())await getCurrentWindow().setFullscreen(value);
    else if(value)await document.documentElement.requestFullscreen();
    else if(document.fullscreenElement)await document.exitFullscreen();
    if(!mounted.current&&value){
      if(isTauri())await getCurrentWindow().setFullscreen(false);
      else if(document.fullscreenElement)await document.exitFullscreen();
      return;
    }
    enteredFullscreen.current=value;
    fullscreenRef.current=value;
    if(mounted.current)setFullscreen(value);
  },[]);

  const close=useCallback(async()=>{
    if(closing.current)return;
    closing.current=true;
    try{
      await fullscreenOperation.current?.catch(()=>{});
      if(enteredFullscreen.current)await setFull(false);
      onClose();
    }catch(error){closing.current=false;if(mounted.current)setActionError(readableError(error));}
  },[onClose,setFull]);

  const toggleFullscreen=useCallback(async()=>{
    if(fullscreenOperation.current)return;
    setFullscreenBusy(true);setActionError('');reveal();
    const operation=(async()=>{
      const actual=isTauri()?await getCurrentWindow().isFullscreen():!!document.fullscreenElement;
      await setFull(!actual);
    })();
    fullscreenOperation.current=operation;
    try{
      await operation;
    }catch(error){if(mounted.current)setActionError(readableError(error));}
    finally{fullscreenOperation.current=null;if(mounted.current)setFullscreenBusy(false);}
  },[reveal,setFull]);

  useEffect(()=>{
    mounted.current=true;
    const node=dialog.current;
    const trigger=document.activeElement;
    node?.showModal();
    reveal();
    if(isTauri())void getCurrentWindow().isFullscreen().then(value=>{
      if(mounted.current){fullscreenRef.current=value;setFullscreen(value);}
    }).catch(error=>{if(mounted.current)setActionError(readableError(error));});
    const fullscreenChange=()=>{fullscreenRef.current=!!document.fullscreenElement;setFullscreen(fullscreenRef.current);if(!fullscreenRef.current)enteredFullscreen.current=false;};
    if(!isTauri())document.addEventListener('fullscreenchange',fullscreenChange);
    return()=>{
      mounted.current=false;previewRequest.current++;
      if(hideTimer.current)clearTimeout(hideTimer.current);
      document.removeEventListener('fullscreenchange',fullscreenChange);
      if(enteredFullscreen.current){
        if(isTauri())void getCurrentWindow().setFullscreen(false).catch(()=>{});
        else if(document.fullscreenElement)void document.exitFullscreen().catch(()=>{});
      }
      node?.close();
      if(trigger instanceof HTMLElement&&trigger.isConnected)trigger.focus();
      else {
        const replacement=[...document.querySelectorAll<HTMLButtonElement>('.photo-open')]
          .find(button=>button.getAttribute('aria-label')===`Открыть ${fileName(initialPhoto.path)}`);
        (replacement||document.querySelector<HTMLInputElement>('.search-box input'))?.focus();
      }
    };
  },[reveal]);

  useEffect(()=>{
    const node=stage.current;if(!node)return;
    const observer=new ResizeObserver(entries=>setViewport({width:entries[0].contentRect.width,height:entries[0].contentRect.height}));
    observer.observe(node);return()=>observer.disconnect();
  },[]);

  useEffect(()=>{
    let active=true;
    const request=++previewRequest.current;
    setImage('');setDetails(photo.details);setFailure('');setActionError('');
    setZoom(1);setFavorite(photo.favorite);setOriginal(false);setFavoriteBusy(false);
    if(stage.current){stage.current.scrollTop=0;stage.current.scrollLeft=0;}
    api.preview(photo.id,2048).then(result=>{
      if(active&&request===previewRequest.current){setImage(assetUrl(result.path));setDetails(result.details);}
    }).catch(error=>{if(active&&request===previewRequest.current)setFailure(readableError(error));});
    return()=>{active=false;};
  },[photo.id,photo.content_revision]);

  useEffect(()=>{
    if(singlePhoto)return;
    let active=true;
    const cached=neighborCache.current.get(card.id)||null;
    neighborRef.current=cached;setNeighbors(cached);
    if(!cached)api.neighbors(card.id,queryRef.current).then(value=>{
      if(!active)return;
      neighborCache.current.set(card.id,value);
      if(neighborCache.current.size>12)neighborCache.current.delete(neighborCache.current.keys().next().value!);
      neighborRef.current=value;setNeighbors(value);
    }).catch(error=>{if(active)setActionError(readableError(error));});
    return()=>{active=false;};
  },[card.id,neighborRevision,queryKey,singlePhoto]);

  // Prefetch adjacent photos (2048 preview) so navigating forward/backward is instantaneous.
  useEffect(()=>{
    if(!neighbors)return;
    const prefetchIds: number[]=[];
    if(neighbors.next)prefetchIds.push(neighbors.next.id);
    if(neighbors.previous)prefetchIds.push(neighbors.previous.id);
    for(const id of prefetchIds){
      api.preview(id,2048).then(result=>{
        const img=new Image();
        img.src=assetUrl(result.path);
      }).catch(()=>{});
    }
  },[neighbors]);

  const navigate=useCallback((direction:-1|1)=>{
    const next=direction===1?neighborRef.current?.next:neighborRef.current?.previous;
    if(!next)return;
    current.current=next;
    neighborRef.current=neighborCache.current.get(next.id)||null;
    setNeighbors(neighborRef.current);setCard(next);reveal();
  },[reveal]);

  useEffect(()=>{
    const keydown=(event:KeyboardEvent)=>{
      if(showFaces)return;
      if(event.target instanceof HTMLElement&&event.target.closest('input,textarea,select,[contenteditable="true"]'))return;
      if(event.altKey||event.ctrlKey||event.metaKey)return;
      if(event.key==='ArrowLeft'||event.key==='ArrowRight'){
        event.preventDefault();navigate(event.key==='ArrowRight'?1:-1);
      }else if(event.key==='Escape'){
        event.preventDefault();event.stopPropagation();
        if(fullscreenRef.current)void setFull(false).catch(error=>setActionError(readableError(error)));
        else void close();
      }else if(event.key.toLowerCase()==='f'&&!event.repeat){
        event.preventDefault();void toggleFullscreen();
      }
    };
    document.addEventListener('keydown',keydown,true);
    return()=>document.removeEventListener('keydown',keydown,true);
  },[navigate,close,setFull,toggleFullscreen,showFaces]);

  useEffect(()=>{
    const node=stage.current;if(!node)return;
    const wheel=(event:WheelEvent)=>{
      if(event.ctrlKey||event.metaKey){event.preventDefault();setZoom(value=>Math.min(4,Math.max(1,value+(event.deltaY<0?.25:-.25))));return;}
      if(zoom>1)return;
      event.preventDefault();
      const now=performance.now();const state=wheelState.current;
      if(now-state.lastStep<280)return;
      if(now-state.lastEvent>180)state.delta=0;
      const delta=Math.abs(event.deltaX)>Math.abs(event.deltaY)?event.deltaX:event.deltaY;
      const scaled=delta*(event.deltaMode===1?16:event.deltaMode===2?node.clientHeight:1);
      if(Math.sign(scaled)!==Math.sign(state.delta))state.delta=0;
      state.delta+=scaled;state.lastEvent=now;
      if(Math.abs(state.delta)>=40){navigate(state.delta>0?1:-1);state.delta=0;state.lastStep=now;}
    };
    node.addEventListener('wheel',wheel,{passive:false});return()=>node.removeEventListener('wheel',wheel);
  },[navigate,zoom]);

  async function toggleFavorite(){
    if(favoriteBusy)return;
    const id=photo.id;setFavoriteBusy(true);setActionError('');
    try{
      const updated=await api.favorite(id,!favorite);
      neighborCache.current.clear();
      if(mounted.current&&current.current.id===id){setFavorite(updated.favorite);setNeighborRevision(n=>n+1);}
      onChanged();
    }catch(error){if(mounted.current&&current.current.id===id)setActionError(readableError(error));}
    finally{if(mounted.current&&current.current.id===id)setFavoriteBusy(false);}
  }

  async function openOriginal(){
    const id=photo.id;const request=++previewRequest.current;
    try{
      const path=await api.original(id);
      if(mounted.current&&current.current.id===id&&request===previewRequest.current){setImage(`${assetUrl(path)}?revision=${photo.content_revision}`);setFailure('');setOriginal(true);setZoom(1);}
    }catch(error){if(mounted.current&&current.current.id===id)setActionError(readableError(error));}
  }

  async function changePortrait(action:'prefer'|'unlink'){
    if(!portrait||portraitBusy)return;
    setPortraitBusy(true);
    setActionError('');
    try{
      await api.portraitChange(action==='prefer'
        ?{action,pair_id:portrait.id,photo_id:photo.id}
        :{action,pair_id:portrait.id});
      if(mounted.current){
        if(action==='unlink'&&activeCard.current===card.id&&query.collapse_portraits)setCard(photo);
        setPortraitState(state=>state?.pair?.id===portrait.id
          ?{...state,pair:action==='unlink'?null:{...state.pair,preferred_id:photo.id}}:state);
        setConfirmUnlink(false);
        neighborCache.current.clear();
        neighborRef.current=null;
        setNeighbors(null);
        setNeighborRevision(n=>n+1);
      }
      onChanged();
    }catch(error){if(mounted.current)setActionError(readableError(error));}
    finally{if(mounted.current)setPortraitBusy(false);}
  }

  const ratio=details&&details.height>0?details.width/details.height:1.5;
  const fittedWidth=Math.min(viewport.width,viewport.height*ratio);
  const fittedHeight=fittedWidth/ratio;
  const pictureStyle={width:fittedWidth*zoom,height:fittedHeight*zoom} as CSSProperties;
  const dt=details?.taken_at?new Date(details.taken_at):new Date(Number(BigInt(photo.modified_ns)/1000000n));

  return <><dialog ref={dialog} className={`photo-viewer ${controls?'controls-visible':''}`} aria-label={`Просмотр фотографии: ${fileName(photo.path)}`} onPointerMove={reveal} onCancel={event=>{event.preventDefault();if(fullscreenRef.current)void setFull(false).catch(error=>setActionError(readableError(error)));else void close();}}>
    <div className="viewer-stage" ref={stage} aria-label="Фотография">
      {failure?<div className="viewer-empty" role="alert"><h2>Предпросмотр недоступен</h2><p>{failure}</p><button type="button" onClick={openOriginal}>{rawPreview?'Открыть полное JPEG-превью':'Открыть оригинал'}</button></div>:image?<div className="viewer-picture" style={pictureStyle}>
        <img src={image} alt={fileName(photo.path)} draggable={false} onError={()=>setFailure('Не удалось отобразить этот формат изображения.')}/>
        <button type="button" className="viewer-favorite" aria-label={favorite?'Убрать из избранного':'Добавить в избранное'} aria-pressed={favorite} disabled={favoriteBusy} title={favorite?'Убрать из избранного':'Добавить в избранное'} onClick={()=>void toggleFavorite()}><Heart size={22} fill={favorite?'currentColor':'none'}/></button>
      </div>:<div className="viewer-empty" role="status"><span className="loading-dot"/><span className="sr-only">Загрузка фотографии</span></div>}
    </div>
    <div className="viewer-caption viewer-chrome" aria-live="polite">{fileName(photo.path)}</div>
    <div className="viewer-controls viewer-chrome" aria-label="Управление просмотром">
      <button type="button" className="icon-button" aria-label="Лица на фотографии" title="Лица на фотографии" onClick={()=>{setShowFaces(true);reveal();}}><Users size={20}/></button>
      <button type="button" className="icon-button" aria-label="Сведения о фотографии" aria-pressed={showInfo} title="Сведения о фотографии" onClick={()=>{setShowInfo(!showInfo);reveal();}}><Info size={20}/></button>
      <button type="button" className="icon-button" aria-label={fullscreen?'Выйти из полноэкранного режима':'На весь экран'} title={fullscreen?'Выйти из полноэкранного режима (Esc)':'На весь экран (F)'} disabled={fullscreenBusy} onClick={()=>void toggleFullscreen()}>{fullscreen?<Minimize size={20}/>:<Maximize size={20}/>}</button>
      <button type="button" className="icon-button" aria-label="Закрыть фотографию" title="Закрыть (Esc)" onClick={()=>void close()}><X size={21}/></button>
    </div>
    <button type="button" className="viewer-prev viewer-chrome" aria-label="Предыдущая фотография" title="Предыдущая фотография (←)" disabled={!neighbors?.previous} onClick={()=>navigate(-1)}><ChevronLeft size={28}/></button>
    <button type="button" className="viewer-next viewer-chrome" aria-label="Следующая фотография" title="Следующая фотография (→)" disabled={!neighbors?.next} onClick={()=>navigate(1)}><ChevronRight size={28}/></button>
    {portrait&&<div className="viewer-portrait viewer-chrome">
      <div className="viewer-portrait-choices" role="group" aria-label="Версии портрета">
        {([['С размытием',portrait.blurred],['Без размытия',portrait.sharp]] as const).map(([label,version])=>
          <button type="button" key={label} aria-pressed={version?.id===photo.id} disabled={!version||portraitBusy}
            onClick={()=>{if(version)setPortraitState({cardId:card.id,pair:portrait,version});reveal();}}>{label}</button>)}
      </div>
      <button type="button" aria-disabled={portrait.preferred_id===photo.id||portraitBusy||!!failure||!image}
        onClick={()=>{if(portrait.preferred_id!==photo.id&&!failure&&image)void changePortrait('prefer');}}>
        {portrait.preferred_id===photo.id?'Выбрано для ленты':'Показывать в ленте'}
      </button>
      {(!portrait.blurred||!portrait.sharp)&&<span className="viewer-portrait-status">Другая версия недоступна</span>}
    </div>}
    <div className="viewer-zoom viewer-chrome" aria-label="Масштаб фотографии"><button type="button" className="icon-button" aria-label="Уменьшить" disabled={zoom<=1} onClick={()=>setZoom(value=>Math.max(1,value-.5))}><Minus size={18}/></button><button type="button" className="viewer-reset-zoom" aria-label={`${Math.round(zoom*100)}% — вписать фотографию в окно`} onClick={()=>setZoom(1)}>{Math.round(zoom*100)}%</button><button type="button" className="icon-button" aria-label="Увеличить" disabled={zoom>=4} onClick={()=>setZoom(value=>Math.min(4,value+.5))}><Plus size={18}/></button><button type="button" className="viewer-original" onClick={()=>void openOriginal()} disabled={original}>{rawPreview?(original?'Полное JPEG-превью':'Полное превью'):(original?'Открыт оригинал':'Оригинал')}</button></div>
    {showInfo&&<aside className="viewer-info" aria-label="Сведения о фотографии" onWheel={event=>event.stopPropagation()}><div><h2>Сведения о фотографии</h2><button type="button" className="icon-button" aria-label="Закрыть сведения" onClick={()=>setShowInfo(false)}><X size={18}/></button></div><dl>
      <dt>{details?.taken_at?'Дата съёмки':'Дата изменения файла'}</dt><dd>{Number.isNaN(dt.valueOf())?'Не указана':dt.toLocaleString('ru-RU')}</dd>
      <dt>{rawPreview?'Разрешение JPEG-превью':'Разрешение'}</dt><dd>{details?`${nf.format(details.width)} × ${nf.format(details.height)}`:'Определяется…'}</dd>
      {rawPreview&&<><dt>Просмотр RAW</dt><dd>Встроенное JPEG-превью камеры. Исходные данные RAW не проявляются.</dd></>}
      <dt>Размер файла</dt><dd>{(photo.size_bytes/1024/1024).toLocaleString('ru-RU',{maximumFractionDigits:1})} МБ</dd>
      <dt>Устройство</dt><dd>{details?.model||details?.make||'Не указано в фотографии'}</dd>
      <dt>Тип кадра</dt><dd style={{display:'flex',alignItems:'center',gap:'8px'}}><span>{isScreenshot?'Скриншот':'Обычное фото'}</span><button type="button" className="text-button" style={{fontSize:'12px',padding:'2px 6px'}} onClick={()=>void toggleScreenshot()}>{isScreenshot?'Это не скриншот':'Сделать скриншотом'}</button></dd>
      <dt>Место</dt><dd>{details?.latitude!=null&&details.longitude!=null?`${details.latitude.toFixed(5)}, ${details.longitude.toFixed(5)}`:'Координаты не указаны'}</dd>
      <dt>Файл</dt><dd className="file-path">{photo.path.replace(/^\\\\\?\\/,'')}</dd>
      {portrait&&<><dt>Портрет</dt><dd className="portrait-unlink">
        {confirmUnlink?<><p>Показывать версии отдельно? Оба файла останутся на диске.</p>
          <button type="button" disabled={portraitBusy} onClick={()=>setConfirmUnlink(false)}>Отмена</button>
          <button type="button" disabled={portraitBusy} onClick={()=>void changePortrait('unlink')}>Разъединить</button></>:
          <button type="button" onClick={()=>setConfirmUnlink(true)}>Разъединить версии</button>}
      </dd></>}
    </dl></aside>}
    {actionError&&<div className="viewer-action-error" role="alert"><span>{actionError}</span><button type="button" className="icon-button" aria-label="Закрыть сообщение" onClick={()=>setActionError('')}><X size={18}/></button></div>}
  </dialog>
  {showFaces&&<PhotoPeopleReview key={photo.id} photoId={photo.id} onClose={()=>{setShowFaces(false);reveal();}}
    onChanged={()=>{neighborCache.current.clear();setNeighborRevision(n=>n+1);onChanged();}}/>}</>;
}
