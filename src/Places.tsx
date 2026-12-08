import {useEffect,useRef,useState} from 'react';
import type {ReactNode} from 'react';
import {useVirtualizer} from '@tanstack/react-virtual';
import {ChevronLeft,ChevronRight,ExternalLink,ImageOff,LocateFixed,MapPin,Minus,Plus,Search,X} from 'lucide-react';
import {api,assetUrl,fileName,readableError} from './api';
import type {Photo,PhotoPage} from './api';
import {placesApi,STREET_TILES_MIN_ZOOM} from './places-api';
import type {City,MapBounds,MapMarker,MapView,PlaceQuery,ViewportResult} from './places-api';
import PlacesMap,{normalLongitude} from './PlacesMap';
import type {MapControls} from './PlacesMap';
import {useThumbnail} from './useThumbnail';
import OfflineMaps,{activeDownload,useOfflineMaps} from './OfflineMaps';
import {useAutomaticOfflineMaps} from './useAutomaticOfflineMaps';
import './places.css';

const PAGE=60;
const number=new Intl.NumberFormat('ru-RU');
const noMarkers:MapMarker[]=[];

function PlaceSearch({onChoose}:{onChoose:(city:City)=>void}){
  const [text,setText]=useState('');
  const [result,setResult]=useState<{term:string;cities:City[];error?:string}|null>(null);
  const [expanded,setExpanded]=useState(false);
  const term=text.trim();
  useEffect(()=>{
    if(term.length<2||!expanded)return;
    let active=true;
    const timer=setTimeout(()=>{
      void placesApi.search(term).then(cities=>{
        if(active)setResult({term,cities});
      }).catch(e=>{if(active)setResult({term,cities:[],error:readableError(e)});});
    },160);
    return ()=>{active=false;clearTimeout(timer);};
  },[term,expanded]);
  function choose(city:City){
    setText(city.name);
    setExpanded(false);
    onChoose(city);
  }
  const current=result?.term===term?result:null;
  return <form className="places-search" role="search" aria-label="Поиск населённого пункта"
    onSubmit={e=>{e.preventDefault();if(current?.cities[0])choose(current.cities[0]);}}
    onBlur={e=>{if(!e.currentTarget.contains(e.relatedTarget))setExpanded(false);}}
    onKeyDown={e=>{if(e.key==='Escape'){e.stopPropagation();setExpanded(false);}}}>
    <label className="search-box"><Search size={17}/><input aria-label="Найти город" type="search" name="place-search"
      placeholder="Найти город" autoComplete="off" maxLength={100} value={text}
      onFocus={()=>setExpanded(true)} onChange={e=>{setText(e.target.value);setExpanded(true);}}/></label>
    {expanded&&term.length>=2&&<div className="places-search-results">
      {current?.cities.length?current.cities.map(city=><button type="button" key={`${city.latitude}:${city.longitude}`}
        onClick={()=>choose(city)}><span>{city.name}</span><small>{city.country}</small></button>)
        :<p role="status">{current?.error??(current?'Город не найден':'Ищем в GeoNames…')}</p>}
    </div>}
  </form>;
}

function StripPhoto({photo,onOpen}:{photo:Photo;onOpen:()=>void}){
  const {result,failure}=useThumbnail(photo);
  const name=fileName(photo.path);
  return <button type="button" className="places-strip-photo photo-open" aria-label={`Открыть ${name}`}
    title={name} onClick={onOpen}>
    {result?<img src={assetUrl(result.path)} alt="" draggable={false}/>
      :<span className="photo-placeholder">{failure?<ImageOff size={20}/>:<span className="loading-dot"/>}</span>}
  </button>;
}

function Filmstrip({query,total,first,size,onOpen}:{query:PlaceQuery;total:number;first?:PhotoPage;size:number;onOpen:(photo:Photo)=>void}){
  const scroll=useRef<HTMLDivElement>(null);
  const [pages,setPages]=useState<Map<number,Photo[]>>(()=>new Map(first?[[0,first.items]]:[]));
  const [failed,setFailed]=useState<Map<number,string>>(new Map());
  const pending=useRef(new Set<number>());
  const active=useRef(false);
  useEffect(()=>{active.current=true;return()=>{active.current=false;};},[]);
  const virtual=useVirtualizer({count:total,horizontal:true,getScrollElement:()=>scroll.current,
    estimateSize:()=>size,gap:6,overscan:3});
  const items=virtual.getVirtualItems();
  const start=Math.floor((items[0]?.index??0)/PAGE)*PAGE;
  const end=Math.floor((items.at(-1)?.index??0)/PAGE)*PAGE;
  useEffect(()=>{virtual.measure();},[virtual,size]);
  useEffect(()=>{
    for(let offset=start;total>0&&offset<=end;offset+=PAGE){
      if(pages.has(offset)||pending.current.has(offset)||failed.has(offset))continue;
      pending.current.add(offset);
      void api.photos({...query,offset,limit:PAGE}).then(result=>{
        if(!active.current)return;
        setPages(previous=>{
          const next=new Map(previous).set(offset,result.items);
          if(next.size>8)next.delete(next.keys().next().value!);
          return next;
        });
      }).catch(e=>{
        if(active.current)setFailed(previous=>new Map(previous).set(offset,readableError(e)));
      }).finally(()=>pending.current.delete(offset));
    }
  },[start,end,query,pages,failed,total]);
  return <div className="places-filmstrip">
    <div ref={scroll} className="places-strip-scroll" tabIndex={0} role="region" aria-label="Фотолента"
      onKeyDown={e=>{
        if(e.target!==e.currentTarget||!['ArrowLeft','ArrowRight','Home','End'].includes(e.key))return;
        e.preventDefault();
        if(e.key==='Home'||e.key==='End')virtual.scrollToIndex(e.key==='Home'?0:total-1);
        else scroll.current?.scrollBy({left:(e.key==='ArrowLeft'?-1:1)*(size+6)});
      }}>
      <div className="places-strip-track" style={{width:virtual.getTotalSize()}}>
        {items.map(item=>{
          const offset=Math.floor(item.index/PAGE)*PAGE;
          const photo=pages.get(offset)?.[item.index-offset];
          return <div key={item.key} className="places-strip-item" style={{left:item.start,width:item.size}}>
            {photo?<StripPhoto photo={photo} onOpen={()=>onOpen(photo)}/>
              :failed.has(offset)?<button type="button" className="places-strip-photo" title={failed.get(offset)} onClick={()=>{
                setFailed(previous=>{const next=new Map(previous);next.delete(offset);return next;});
              }}>Повторить</button>:<span className="photo-placeholder"><span className="loading-dot"/></span>}
          </div>;
        })}
      </div>
    </div>
    {total>4&&<div className="places-strip-arrows">
      <button type="button" className="icon-button" aria-label="Предыдущие снимки" onClick={()=>scroll.current?.scrollBy({left:-scroll.current.clientWidth})}><ChevronLeft size={17}/></button>
      <button type="button" className="icon-button" aria-label="Следующие снимки" onClick={()=>scroll.current?.scrollBy({left:scroll.current.clientWidth})}><ChevronRight size={17}/></button>
    </div>}
  </div>;
}

interface Snapshot extends ViewportResult {key:number;query:PlaceQuery}

export default function Places({query,revision,size,filters,onOpen,onError,favorite,onFavorite}:{
  query:PlaceQuery;revision:number;size:number;filters:ReactNode;favorite:boolean;onFavorite:(favorite:boolean)=>void;
  onOpen:(photo:Photo,query:PlaceQuery)=>void;onError:(message:string)=>void;
}){
  const controls=useRef<MapControls|null>(null);
  const [ready,setReady]=useState(false);
  const [view,setView]=useState<MapView|null>(null);
  const [snapshot,setSnapshot]=useState<Snapshot|null>(null);
  const [pending,setPending]=useState(true);
  const [failure,setFailure]=useState('');
  const [retry,setRetry]=useState(0);
  const [online,setOnline]=useState(()=>localStorage.getItem('photo-roll-map-online')==='true');
  const [tileError,setTileError]=useState(false);
  const [petersburgDetail,setPetersburgDetail]=useState(false);
  const [clearing,setClearing]=useState(false);
  const [selected,setSelected]=useState<{latitude:number;longitude:number}|null>(null);
  const [cluster,setCluster]=useState<MapMarker|null>(null);
  const [offlineOpen,setOfflineOpen]=useState(false);
  const [offlineSelection,setOfflineSelection]=useState<{title:string;bounds:MapBounds}|null>(null);
  const offlineButton=useRef<HTMLButtonElement>(null);
  const offline=useOfflineMaps();
  const generation=useRef(0);
  const fitGeneration=useRef(0);
  const fitted=useRef(false);
  const queryKey=JSON.stringify(query);
  const automaticOffline=useAutomaticOfflineMaps(offline,view,queryKey,revision,offlineOpen);

  useEffect(()=>{
    if(!ready||fitted.current)return;
    let active=true;
    const token=++fitGeneration.current;
    void placesApi.extent(JSON.parse(queryKey)).then(bounds=>{
      if(!active||token!==fitGeneration.current)return;
      fitted.current=true;
      if(bounds)controls.current?.fit(bounds);
    }).catch(e=>{if(active)onError(readableError(e));});
    return ()=>{active=false;};
  },[ready,queryKey,revision,onError]);

  useEffect(()=>{
    if(!view)return;
    const key=++generation.current;
    setPending(true);
    setFailure('');
    setCluster(null);
    setSelected(null);
    const timer=setTimeout(()=>{
      const current:PlaceQuery={...JSON.parse(queryKey),bounds:view.bounds};
      void placesApi.viewport(current,view,PAGE).then(result=>{
        if(key!==generation.current)return;
        setSnapshot({...result,key,query:current});
        setPending(false);
      }).catch(error=>{
        if(key!==generation.current)return;
        setSnapshot(null);
        setFailure(readableError(error));
        setPending(false);
      });
    },110);
    return ()=>{clearTimeout(timer);generation.current++;};
  },[view,queryKey,revision,retry]);

  function move(){
    fitGeneration.current++;
    fitted.current=true;
    generation.current++;
    setPending(true);
    setCluster(null);
    setSelected(null);
    setView(null);
  }
  function toggle(value:boolean){
    localStorage.setItem('photo-roll-map-online',String(value));
    setOnline(value);
  }
  async function clearCache(){
    setClearing(true);
    toggle(false);
    try{
      await controls.current?.stopTiles();
      await placesApi.clearTiles();
    }catch(error){onError(readableError(error));}
    finally{setClearing(false);}
  }
  async function fit(){
    const key=++fitGeneration.current;
    try{
      const bounds=await placesApi.extent(query);
      if(key===fitGeneration.current&&bounds)controls.current?.fit(bounds);
    }catch(error){onError(readableError(error));}
  }
  function open(photo:Photo,scope:PlaceQuery){
    const latitude=photo.details?.latitude;
    const longitude=photo.details?.longitude;
    if(latitude!=null&&longitude!=null)setSelected({latitude,longitude});
    onOpen(photo,scope);
  }
  function markerClick(item:MapMarker){
    if(!snapshot||pending)return;
    if(item.count>1){setSelected(null);setCluster(item);return;}
    const key=generation.current;
    void api.photo(item.id).then(photo=>{
      if(key===generation.current){
        setCluster(null);
        open(photo,snapshot.query);
      }
    }).catch(error=>onError(readableError(error)));
  }
  const clusterQuery=snapshot&&cluster?{...snapshot.query,bounds:cluster.bounds}:null;
  const total=snapshot?.page.total??0;
  const refreshing=pending||!view;
  const streetStatus=tileError?'Подложка недоступна · обзорная карта'
    :view&&view.zoom<STREET_TILES_MIN_ZOOM?'Приблизьте карту, чтобы увидеть улицы'
    :'Провайдеру видна область карты';
  return <section className="places-page">
    <header className="places-header">
      <h1>Места</h1>
      <div className="places-header-actions">
        <PlaceSearch onChoose={city=>{
          fitGeneration.current++;
          fitted.current=true;
          controls.current?.center(city.latitude,city.longitude,12);
        }}/>
        <button ref={offlineButton} type="button" aria-expanded={offlineOpen} aria-controls={offlineOpen?'places-offline-panel':undefined}
          onClick={()=>setOfflineOpen(value=>!value)}><MapPin size={16}/>
          {activeDownload(offline.status)&&!offlineOpen?'Скачиваем карту…':'Офлайн-карты'}
        </button>
      </div>
    </header>
    <div className="places-filter-row">{filters}<label className="places-favorite">
      <input type="checkbox" checked={favorite} onChange={e=>onFavorite(e.target.checked)}/>Избранное
    </label></div>
    <div className="places-map-row">
    <div className="places-frame">
      <PlacesMap online={online} markers={snapshot?.markers??noMarkers} onMarker={markerClick}
        ready={value=>{controls.current=value;setReady(true);}} onView={setView} onMove={move} onFailure={setTileError}
        onPetersburgDetail={setPetersburgDetail} regions={offline.regions} selection={offlineOpen?offlineSelection?.bounds??null:null}/>
      <div className="places-map-controls" aria-label="Управление картой">
        <button className="icon-button" type="button" aria-label="Приблизить" title="Приблизить" onClick={()=>controls.current?.zoom(1)}><Plus size={19}/></button>
        <button className="icon-button" type="button" aria-label="Отдалить" title="Отдалить" onClick={()=>controls.current?.zoom(-1)}><Minus size={19}/></button>
        <button className="icon-button" type="button" aria-label="Показать все снимки" title="Показать все снимки" onClick={()=>void fit()}><LocateFixed size={18}/></button>
      </div>
      {cluster&&clusterQuery&&<div className="places-cluster" key={`cluster-${snapshot?.key}-${cluster.id}`}>
        <div className="places-cluster-heading"><h3>{number.format(cluster.count)} фото в группе</h3>
          <button type="button" className="icon-button compact" aria-label="Закрыть группу" onClick={()=>{setCluster(null);setSelected(null);}}><X size={16}/></button>
        </div>
        <Filmstrip query={clusterQuery} total={cluster.count} size={86} onOpen={photo=>open(photo,clusterQuery)}/>
        <button type="button" onClick={()=>controls.current?.fit(cluster.bounds,19)}>Приблизить группу</button>
      </div>}
      <div className="places-attribution">
        <span>Natural Earth</span>
        {(online||petersburgDetail||offline.regions.length>0)&&<button type="button" onClick={()=>void placesApi.attribution().catch(e=>onError(readableError(e)))}>© OpenStreetMap contributors</button>}
        {offline.regions.length>0&&<span>VersaTiles · ODbL</span>}
      </div>
    </div>
    {offlineOpen&&<OfflineMaps model={offline} view={view} query={query} revision={revision} automatic={automaticOffline}
      selection={offlineSelection} onSelect={(next,fit)=>{
        setOfflineSelection(next);
        if(fit&&next)controls.current?.fit(next.bounds,14);
      }} onShow={(bounds,minZoom)=>{setOfflineSelection(null);controls.current?.fit(bounds,16,minZoom);}}
      onClose={()=>{setOfflineOpen(false);offlineButton.current?.focus();}}/>}
    </div>
    <div className="places-strip-heading">
      <h2>Снимки на карте</h2>
      <span className="places-count" role="status">{refreshing?'Обновляем…':`${number.format(total)} фото`}</span>
      {selected&&<button className="places-external" type="button" onClick={()=>void placesApi.external(selected.latitude,normalLongitude(selected.longitude)).catch(e=>onError(readableError(e)))}><ExternalLink size={16}/>Открыть в Яндекс Картах</button>}
    </div>
    {refreshing&&!snapshot?<div className="places-strip-empty" aria-hidden="true"/>
      :failure?<div className="places-strip-empty" role="alert">{failure}<button type="button" onClick={()=>setRetry(n=>n+1)}>Повторить</button></div>
      :snapshot&&total>0?<Filmstrip key={snapshot.key} query={snapshot.query} total={total} first={snapshot.page}
        size={Math.round(size*.6)} onOpen={photo=>open(photo,snapshot.query)}/>
      :<p className="places-strip-empty">В этой области нет фотографий</p>}
    <footer className="places-footer">
      <label title="OpenStreetMap получает область просмотра в виде номеров тайлов">
        <input type="checkbox" checked={online} disabled={clearing} onChange={e=>toggle(e.target.checked)}/>Уличная подложка онлайн
      </label>
      {online&&<span className="places-network" role="status">{streetStatus}</span>}
      <button type="button" className="text-button" disabled={clearing} onClick={()=>void clearCache()}>
        {clearing?'Очищаем кэш…':'Очистить кэш карты'}
      </button>
    </footer>
  </section>;
}
