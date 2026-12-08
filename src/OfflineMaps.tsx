import {useEffect,useRef,useState} from 'react';
import {Download,FolderOpen,MapPin,Trash2,X} from 'lucide-react';
import {readableError} from './api';
import {installedBounds,offlineMaps} from './offline-maps-api';
import type {OfflineLibrary,OfflineRegion,OfflineStatus,OfflineSuggestion} from './offline-maps-api';
import type {MapBounds,MapView,PlaceQuery} from './places-api';

type Selection={title:string;bounds:MapBounds};
const emptyRegions:OfflineRegion[]=[];
const number=new Intl.NumberFormat('ru-RU',{maximumFractionDigits:1});

export function activeDownload(status:OfflineStatus|null){
  return status?.phase==='index'||status?.phase==='download';
}

export function useOfflineMaps(){
  const [library,setLibrary]=useState<OfflineLibrary|null>(null);
  const [status,setStatus]=useState<OfflineStatus|null>(null);
  const [failure,setFailure]=useState('');
  const [sending,setSending]=useState(false);
  async function refresh(){
    try {setLibrary(await offlineMaps.library());}
    catch(error){setFailure(readableError(error));}
  }
  const phase=status?.phase;
  const running=activeDownload(status);
  useEffect(()=>{
    let active=true;
    let timer:ReturnType<typeof setTimeout>;
    async function poll(){
      try{
        const next=await offlineMaps.status();
        if(!active)return;
        setStatus(next);
        if(activeDownload(next))timer=setTimeout(()=>void poll(),450);
      }catch(error){if(active)setFailure(readableError(error));}
    }
    void poll();
    return ()=>{active=false;clearTimeout(timer);};
  },[running]);
  useEffect(()=>{
    if(!phase||phase==='installed')void refresh();
  },[phase,status?.region_id]);
  async function action(work:()=>Promise<void>){
    setFailure('');
    setSending(true);
    try{await work();return true;}
    catch(error){setFailure(readableError(error));return false;}
    finally{setSending(false);}
  }
  return {
    library,regions:library?.regions??emptyRegions,status,failure,sending,
    start:(selection:Selection,automatic=false)=>action(async()=>setStatus(await offlineMaps.start(selection.bounds,selection.title,automatic))),
    cancel:()=>action(offlineMaps.cancel),
    remove:(id:string)=>action(async()=>{await offlineMaps.remove(id);await refresh();}),
  };
}

function bytes(size:number){
  if(size>=1024*1024)return `${number.format(size/(1024*1024))} МиБ`;
  return `${number.format(size/1024)} КиБ`;
}

export default function OfflineMaps({
  model,view,query,revision,selection,onSelect,onShow,onClose,automatic,
}:{
  model:ReturnType<typeof useOfflineMaps>;view:MapView|null;query:PlaceQuery;revision:number;
  selection:Selection|null;onSelect:(selection:Selection|null,fit?:boolean)=>void;
  onShow:(bounds:MapBounds,minZoom:number)=>void;onClose:()=>void;
  automatic:{enabled:boolean;toggle:(enabled:boolean)=>void;exclude:(id:string)=>void};
}){
  const [suggestions,setSuggestions]=useState<OfflineSuggestion[]|null>(null);
  const [suggestionsError,setSuggestionsError]=useState('');
  const [remove,setRemove]=useState<string|null>(null);
  const close=useRef<HTMLButtonElement>(null);
  const queryKey=JSON.stringify(query);
  useEffect(()=>close.current?.focus(),[]);
  useEffect(()=>{
    let active=true;
    setSuggestionsError('');
    void offlineMaps.suggestions(JSON.parse(queryKey)).then(groups=>{
      if(active)setSuggestions(groups);
    }).catch(error=>{if(active)setSuggestionsError(readableError(error));});
    return ()=>{active=false;};
  },[queryKey,revision]);
  const {status,library,regions,sending,failure}=model;
  const busy=activeDownload(status);
  const blocked=busy||sending;
  const title=selection?.title??'';
  return <aside id="places-offline-panel" className="places-offline-panel" aria-label="Офлайн-карты"
    onKeyDown={event=>{if(event.key==='Escape'){event.stopPropagation();onClose();}}}>
    <header>
      <h2>Офлайн-карты</h2>
      <button ref={close} className="icon-button compact" type="button" aria-label="Закрыть офлайн-карты" onClick={onClose}><X size={17}/></button>
    </header>
    <div className="places-offline-scroll">
      <label>
        <input type="checkbox" checked={automatic.enabled} onChange={event=>automatic.toggle(event.target.checked)}/>
        {' '}Автоматически скачивать карту вокруг снимков
      </label>
      <button className="places-offline-capture" type="button" disabled={!view||blocked} onClick={()=>{
        if(!view)return;
        const {south,north,west,east}=view.bounds;
        const middle=((west+east)/2+540)%360-180;
        onSelect({title:`${((south+north)/2).toFixed(3)}°, ${middle.toFixed(3)}°`,bounds:view.bounds});
      }}><MapPin size={16}/>Выбрать видимую область</button>
      {selection&&<form className="places-offline-selection" onSubmit={event=>{
        event.preventDefault();
        if(!blocked&&title.trim())void model.start(selection);
      }}>
        <label>Название области
          <input value={title} onChange={event=>onSelect({...selection,title:event.target.value})} maxLength={120} disabled={blocked}/>
        </label>
        <p>Будет скачана область в рамке. Для загрузки нужен интернет.</p>
        <div className="places-offline-actions">
          <button type="submit" className="primary" disabled={blocked||!title.trim()}><Download size={16}/>{status?.phase==='failed'?'Повторить':'Скачать'}</button>
          <button type="button" disabled={blocked} onClick={()=>onSelect(null)}>Сбросить</button>
        </div>
      </form>}
      {(status?.phase||failure)&&<div className="places-offline-job">
        <p role={failure||status?.phase==='failed'?'alert':'status'}>{
          failure||(status?.phase==='index'?(status.total?`Подготовка области · ${status.done} из ${status.total}`:'Читаем оглавление карты…')
            :status?.phase==='download'?`Скачано ${number.format(status.done)} из ${number.format(status.total)} тайлов`:status?.message)
        }</p>
        {busy&&<>
          <progress aria-label="Ход загрузки карты" max={status?.total||1} value={status?.total?status.done:undefined}/>
          <button type="button" disabled={sending} onClick={()=>void model.cancel()}>Отменить загрузку</button>
        </>}
      </div>}
      <section aria-label="Предложения по снимкам">
        <h3>По вашим снимкам</h3>
        {suggestionsError?<p role="alert">{suggestionsError}</p>:suggestions?.length?<ul>{suggestions.map((group,index)=>
          <li key={index}><button type="button" disabled={blocked} onClick={()=>onSelect({title:group.name,bounds:group.bounds},true)}>
            <span>{group.name}</span><small>{number.format(group.count)} фото</small>
          </button></li>)}</ul>:<p>{suggestions?'В текущей выборке нет снимков с координатами.':'Ищем области по координатам…'}</p>}
      </section>
      <section aria-label="Скачанные области">
        <h3>Скачанные области</h3>
        {regions.length?<ul>{regions.map(region=><li key={region.id}>
          <div className="places-offline-region">
            <button type="button" onClick={()=>onShow(installedBounds(region.area),region.min_zoom)}><span>{region.title}</span><small>{bytes(region.bytes)}</small></button>
            <button type="button" className="icon-button compact" aria-label={`Удалить карту «${region.title}»`}
              disabled={blocked} onClick={()=>setRemove(region.id)}><Trash2 size={16}/></button>
          </div>
          {remove===region.id&&<div className="places-offline-actions">
            <button type="button" disabled={blocked} onClick={()=>void model.remove(region.id).then(removed=>{
              if(removed){automatic.exclude(region.id);setRemove(null);}
            })}>Удалить карту</button>
            <button type="button" onClick={()=>setRemove(null)}>Оставить</button>
          </div>}
        </li>)}</ul>:<p>Скачанных областей пока нет.</p>}
        {library&&<p className="places-offline-location"><FolderOpen size={15}/><span>{library.directory}</span></p>}
      </section>
    </div>
  </aside>;
}
