import {useEffect,useMemo,useRef,useState} from 'react';
import {useVirtualizer} from '@tanstack/react-virtual';
import {ChevronDown,ChevronUp,Heart,ImageOff,Layers,RotateCcw} from 'lucide-react';
import StackPanel from './StackPanel';
import './stacks.css';
import './portraits.css';
import {api,assetUrl,fileName,readableError} from './api';
import type {Photo,Query,Preview,DayGroup} from './api';

const PAGE=100;
// Retain only a small working set of decoded URLs; originals are never put here.
const previews=new Map<string,Preview>();

type ThumbnailJob={cancelled:boolean;run:()=>Promise<void>};
const thumbnailJobs:ThumbnailJob[]=[];
let runningThumbnails=0;
function drainThumbnails(){
  while(runningThumbnails<2&&thumbnailJobs.length){
    const job=thumbnailJobs.shift()!;if(job.cancelled)continue;
    runningThumbnails++;
    void job.run().finally(()=>{runningThumbnails--;drainThumbnails();});
  }
}

export function Tile({photo,onOpen,onFavorite,selected=false,selecting=false,onSelect}:{photo:Photo;onOpen:(p:Photo)=>void;onFavorite:(p:Photo)=>void;selected?:boolean;selecting?:boolean;onSelect?:(p:Photo,e:React.MouseEvent)=>void}) {
  const key=`${photo.id}:${photo.content_revision}`;
  const [result,setResult]=useState<Preview|null>(()=>previews.get(key)||null);
  const [failure,setFailure]=useState('');
  const [retry,setRetry]=useState(0);
  useEffect(()=> {
    let active=true;
    const cached=previews.get(key);
    if(cached){setResult(cached);return;}
    setResult(null);setFailure('');
    const job:ThumbnailJob={cancelled:false,run:async()=>{
      try{
        const value=await api.preview(photo.id,512);
        previews.set(key,value);
        if(previews.size>400)previews.delete(previews.keys().next().value!);
        if(active)setResult(value);
      }catch(error){if(active)setFailure(readableError(error));}
    }};
    thumbnailJobs.push(job);drainThumbnails();
    return()=>{active=false;job.cancelled=true;};
  },[key,photo.id,retry]);
  return <div className="photo-tile">
    <button type="button" className={`photo-open ${selected?'is-selected':''}`} onClick={e=>{if(onSelect&&(selecting||e.ctrlKey||e.metaKey||e.shiftKey)){onSelect(photo,e);return;}onOpen({...photo,details:result?.details||photo.details});}} aria-label={`${selecting?'Выбрать':'Открыть'} ${fileName(photo.path)}`} aria-description={photo.portrait_other_id?'Портрет':undefined} aria-pressed={selecting?selected:undefined}>
      {result?<img src={assetUrl(result.path)} alt="" width="512" height="384" draggable={false}/>:<span className={`photo-placeholder ${failure?'has-error':''}`}>
        {failure?<><ImageOff size={24}/><span>Нет миниатюры</span></>:<span className="loading-dot"/>}
      </span>}
    </button>
    {photo.portrait_other_id&&<span className="portrait-badge" aria-hidden="true">Портрет</span>}
    {selecting&&<label className="photo-select"><input type="checkbox" aria-label={`Выбрать ${fileName(photo.path)}`} checked={selected} onChange={e=>onSelect?.(photo,e.nativeEvent as unknown as React.MouseEvent)}/><span className="sr-only">{selected?'Выбрано':'Не выбрано'}</span></label>}
    <button type="button" className={`tile-favorite ${photo.favorite?'is-favorite':''}`} aria-pressed={photo.favorite} aria-label={photo.favorite?'Убрать из избранного':'Добавить в избранное'} onClick={()=>onFavorite(photo)}><Heart size={20} fill={photo.favorite?'currentColor':'none'}/></button>
    {failure&&<button type="button" className="thumbnail-retry" title={failure} aria-label={`Повторить создание миниатюры ${fileName(photo.path)}`} onClick={()=>setRetry(n=>n+1)}><RotateCcw size={16}/></button>}
  </div>;
}


function dayLabel(day:string|null,today:Date){
  if(!day)return 'Дата съёмки неизвестна';
  const key=(d:Date)=>`${d.getFullYear().toString().padStart(4,'0')}-${String(d.getMonth()+1).padStart(2,'0')}-${String(d.getDate()).padStart(2,'0')}`;
  if(day===key(today))return 'Сегодня';
  const yesterday=new Date(today);yesterday.setDate(yesterday.getDate()-1);
  if(day===key(yesterday))return 'Вчера';
  const [year,month,date]=day.split('-').map(Number);
  const d=new Date(0);d.setFullYear(year,month-1,date);d.setHours(12,0,0,0);
  return new Intl.DateTimeFormat('ru-RU',{day:'numeric',month:'long',year:'numeric'}).format(d).replace(/\s?г\.$/,'');
}
export default function Gallery({query,revision,size,onOpen,onCount,onError,onAddFolder,onCreateEvent,selectionActions,selectionOnly=false,forceSelecting=false,selectionActionLabel='Создать событие'}:{query:Omit<Query,'offset'|'limit'>;revision:number;size:number;onOpen:(p:Photo,stackId?:number)=>void;onCount:(n:number)=>void;onError:(e:string)=>void;onAddFolder:()=>void;onCreateEvent?:(ids:number[])=>void;selectionOnly?:boolean;selectionActions?:(ids:number[],clear:()=>void)=>React.ReactNode;forceSelecting?:boolean;selectionActionLabel?:string}) {
  const scroller=useRef<HTMLDivElement>(null);
  const [width,setWidth]=useState(1000),[pages,setPages]=useState(new Map<number,Photo[]>()),[groups,setGroups]=useState<DayGroup[]>([]);
  const [loading,setLoading]=useState(true),[failure,setFailure]=useState(''),[reload,setReload]=useState(0),[today,setToday]=useState(()=>new Date());
  const [opened,setOpened]=useState<{photo:Photo;index:number}|null>(null);
  const [selecting,setSelecting]=useState(selectionOnly),[selected,setSelected]=useState<Set<number>>(()=>new Set());
  const anchor=useRef<{id:number;index:number;queryKey:string}|null>(null),selectionJob=useRef(0);
  const generation=useRef(0),pending=useRef(new Set<number>());
  const queryKey=JSON.stringify(query),lastQuery=useRef('');
  useEffect(()=>{if(forceSelecting)setSelecting(true);},[forceSelecting]);
  const queryRef=useRef(query);queryRef.current=query;
  const pageRef=useRef(pages);pageRef.current=pages;
  const countCallback=useRef(onCount);countCallback.current=onCount;
  const columns=Math.max(2,Math.floor((width+6)/(size+6)));
  const height=Math.floor(((width-(columns-1)*6)/columns)*.75)+6+(query.group_similar?34:0);
  // Only day/count metadata is retained for the complete result. No photo list
  // or per-row array is materialized. Binary search maps a virtual row to a day.
  const layout=useMemo(()=>{
    let rows=0,offset=0;
    const days=groups.map(group=>{const d={...group,row:rows,offset};rows+=1+Math.ceil(group.count/columns);offset+=group.count;return d;});
    return {days,rows,total:offset};
  },[groups,columns]);
  function groupAt(index:number){let low=0,high=layout.days.length-1;while(low<high){const mid=Math.ceil((low+high)/2);if(layout.days[mid].row<=index)low=mid;else high=mid-1;}return layout.days[low];}
  const openDay=opened?layout.days.find(d=>opened.index>=d.offset&&opened.index<d.offset+d.count):null;
  const openRow=opened&&openDay?openDay.row+1+Math.floor((opened.index-openDay.offset)/columns):null;
  const baseIndex=(index:number)=>openRow!==null&&index>openRow?index-1:index;
  const isPanel=(index:number)=>openRow!==null&&index===openRow+1;
  const virtualizer=useVirtualizer({count:layout.rows+(openRow!==null?1:0),getScrollElement:()=>scroller.current,estimateSize:index=>isPanel(index)?400:groupAt(baseIndex(index))?.row===baseIndex(index)?36:height,overscan:3});
  const items=virtualizer.getVirtualItems();
  const needed=new Set<number>();
  for(const row of items){if(isPanel(row.index))continue;const index=baseIndex(row.index),group=groupAt(index);if(!group||index===group.row)continue;const start=group.offset+(index-group.row-1)*columns;for(let i=start;i<Math.min(start+columns,group.offset+group.count);i++)needed.add(Math.floor(i/PAGE));}
  const rangeKey=[...needed].join(',');
  // A catalog refresh must not dismiss a series the user is inspecting.
  // A changed query has a different result set, so its disclosure closes.
  useEffect(()=>setOpened(null),[queryKey]);
  useEffect(()=>{anchor.current=null;selectionJob.current++;},[queryKey]);
  useEffect(()=>{if(query.album_id||!revision||!selected.size)return;let active=true;const checked=new Set(selected);api.existingPhotoIds([...checked]).then(ids=>{if(!active)return;const live=new Set(ids);setSelected(old=>{const next=new Set(old);for(const id of checked)if(!live.has(id))next.delete(id);return next;});}).catch(e=>{if(active)onError(readableError(e));});return()=>{active=false;};},[revision]);
  useEffect(()=>{const timer=setInterval(()=>setToday(new Date()),30_000);return()=>clearInterval(timer);},[]);
  useEffect(()=>{const node=scroller.current;if(!node)return;const observer=new ResizeObserver(entries=>setWidth(entries[0].contentRect.width));observer.observe(node);return()=>observer.disconnect();},[]);
  useEffect(()=>{virtualizer.measure();},[height,layout,openRow,virtualizer]);
  useEffect(()=>{
    const version=++generation.current,reset=lastQuery.current!==queryKey;lastQuery.current=queryKey;
    pending.current=new Set();setFailure('');
    if(reset||pageRef.current.size===0)setLoading(true);
    if(reset){setOpened(null);setPages(new Map());setGroups([]);scroller.current?.scrollTo({top:0});}
    Promise.all([api.galleryGroups(queryRef.current),api.photos({...queryRef.current,offset:0,limit:PAGE})]).then(([days,page])=>{
      if(version!==generation.current)return;
      setPages(new Map([[0,page.items]]));setGroups(days);
      setOpened(old=>{
        if(!old)return null;
        const position=page.items.findIndex(p=>p.stack?.id===old.photo.stack?.id);
        if(position>=0)return {photo:page.items[position],index:position};
        // The refreshed first page covers this position: the stack left the result.
        if(old.index<PAGE||!days.length)return null;
        return old;
      });countCallback.current(days.reduce((n,d)=>n+(d.originals??d.count),0));setLoading(false);
    }).catch(error=>{if(version===generation.current){setFailure(readableError(error));setLoading(false);}});
    return()=>{generation.current++;};
  },[queryKey,revision,reload]);
  useEffect(()=>{
    if(loading||failure)return;const wanted=rangeKey?rangeKey.split(',').map(Number):[],version=generation.current;
    for(const page of wanted){
      if(pageRef.current.has(page)||pending.current.has(page))continue;pending.current.add(page);
      api.photos({...queryRef.current,offset:page*PAGE,limit:PAGE}).then(result=>{
        if(version!==generation.current)return;pending.current.delete(page);
        setPages(previous=>{const next=new Map(previous);next.set(page,result.items);for(const cached of next.keys()){if(next.size<=8)break;if(!wanted.includes(cached))next.delete(cached);}return next;});
      }).catch(e=>{if(version===generation.current){pending.current.delete(page);setFailure(readableError(e));}});
    }
  },[rangeKey,loading,failure,queryKey,revision,pages]);
  async function toggleFavorite(photo:Photo){try{await api.favorite(photo.id,!photo.favorite);setReload(n=>n+1);}catch(e){onError(readableError(e));}}
  async function selectPhoto(photo:Photo,index:number,event:React.MouseEvent){
    setSelecting(true);
    if(event.shiftKey&&anchor.current?.queryKey===queryKey){
      const job=++selectionJob.current,from=anchor.current.index,to=index,lo=Math.min(from,to),hi=Math.max(from,to);let range:number[]=[];
      try{for(let offset=Math.floor(lo/PAGE)*PAGE;offset<=hi;offset+=PAGE){if(job!==selectionJob.current)return;const page=await api.photos({...queryRef.current,offset,limit:PAGE});const a=Math.max(0,lo-offset),b=Math.min(page.items.length,hi-offset+1);range.push(...page.items.slice(a,b).map(p=>p.id));}}
      catch(e){onError(readableError(e));return;}
      if(job!==selectionJob.current)return;setSelected(old=>{const next=new Set(event.ctrlKey||event.metaKey?old:[]);range.forEach(id=>next.add(id));return next;});return;
    }
    setSelected(old=>{const next=new Set(old);if(next.has(photo.id))next.delete(photo.id);else next.add(photo.id);return next;});
    anchor.current={id:photo.id,index,queryKey};
  }
  function clearSelection(){setSelected(new Set());anchor.current=null;setSelecting(false);selectionJob.current++;}
  function closeStack(){const id=opened?.photo.stack?.id,top=scroller.current?.scrollTop??0;setOpened(null);requestAnimationFrame(()=>{scroller.current?.scrollTo({top});const button=scroller.current?.querySelector<HTMLButtonElement>(`[data-stack-toggle="${id}"]`);(button??scroller.current)?.focus({preventScroll:true});});}
  function toggleStack(photo:Photo,index:number){if(opened?.photo.stack?.id===photo.stack?.id){closeStack();return;}setOpened({photo,index});}
  const filtered=!!(query.capture_day||query.person_id||query.person_ids?.length||query.search||query.favorite_only||query.root_id||query.year||query.camera||query.place_id);
  return <div className="gallery-container">
    <div className="selection-toolbar">{!selectionOnly&&<button type="button" aria-pressed={selecting} className={selecting?'primary':''} onClick={()=>{if(selecting){clearSelection();return;}setSelecting(true);anchor.current=null;}}>Выбрать</button>}{selecting&&<><strong aria-live="polite">Выбрано: {selected.size.toLocaleString('ru-RU')}</strong><span className="selection-help">Щёлкните фото · Ctrl — добавить или снять · Shift — диапазон</span>{selected.size>0&&onCreateEvent&&<button type="button" className="primary" onClick={()=>onCreateEvent([...selected])}>{selectionActionLabel}</button>}{selected.size>0&&selectionActions?.([...selected],clearSelection)}<button type="button" onClick={()=>setSelected(new Set())}>Снять выделение</button>{!selectionOnly&&<button type="button" onClick={clearSelection}>Готово</button>}</>}</div>
    <div ref={scroller} className="gallery-scroll" tabIndex={-1} data-guide="gallery" data-cache-pages={pages.size} data-groups={groups.length} aria-label="Фотографии" aria-busy={loading}>
    {loading?<div className="empty-state" role="status"><span className="loading-dot"/><p>Открываем медиатеку…</p></div>:failure?<div className="empty-state" role="alert"><ImageOff size={36}/><h2>Не удалось загрузить фотографии</h2><p>{failure}</p><button type="button" onClick={()=>setReload(n=>n+1)}>Повторить</button></div>:layout.total===0?<div className="empty-state"><ImageOff size={42}/><h2>{filtered?'Подходящих фотографий пока нет':'Добавьте первую папку'}</h2><p>{query.capture_day?'Снимки за этот день больше не доступны в медиатеке.':filtered?'Измените условия или сбросьте фильтры. Выбранные люди должны быть вместе на одном снимке.':'Подключите фотографии на компьютере. Они останутся в своих папках.'}</p>{!filtered&&<button type="button" onClick={onAddFolder}>Добавить папку</button>}</div>:<div className="virtual-canvas" style={{height:virtualizer.getTotalSize()}}>
      {items.map(row=>{
        if(isPanel(row.index)&&opened?.photo.stack)return <div key={`panel-${opened.photo.stack.id}`} className="stack-panel-row" id={`stack-panel-${opened.photo.stack.id}`} style={{transform:`translateY(${row.start}px)`,height:400}}><StackPanel info={opened.photo.stack} query={query} revision={revision} onOpen={onOpen} onClose={closeStack} onChanged={()=>setReload(n=>n+1)} onError={onError} selected={selected} selecting={selecting} onTogglePhoto={p=>{setSelecting(true);setSelected(old=>{const next=new Set(old);next.has(p.id)?next.delete(p.id):next.add(p.id);return next;});}} onToggleSeries={ids=>{setSelecting(true);setSelected(old=>{const next=new Set(old),all=ids.every(id=>next.has(id));ids.forEach(id=>all?next.delete(id):next.add(id));return next;});}}/></div>;
        const index=baseIndex(row.index),group=groupAt(index);if(!group)return null;
        if(index===group.row)return <h2 className="day-heading" key={`day-${group.day}`} style={{transform:`translateY(${row.start}px)`}}>{dayLabel(group.day,today)}<small>{(group.originals??group.count).toLocaleString('ru-RU')} фото{group.originals!==undefined?` · ${group.count.toLocaleString('ru-RU')} в ленте`:''}</small></h2>;
        const start=group.offset+(index-group.row-1)*columns;
        return <div className="photo-row" data-day={group.day??'unknown'} key={row.key} style={{transform:`translateY(${row.start}px)`,height,gridTemplateColumns:`repeat(${columns},minmax(0,1fr))`}}>{Array.from({length:Math.min(columns,group.offset+group.count-start)},(_,col)=>{
          const offset=start+col,photo=pages.get(Math.floor(offset/PAGE))?.[offset%PAGE];if(!photo)return <div className="photo-placeholder" key={`pending-${offset}`} aria-hidden="true"/>;
          const info=photo.stack,expanded=opened?.photo.stack?.id===info?.id&&!!info;
          return <article className={`stack-card ${info?'has-stack':''} ${expanded?'is-expanded':''}`} data-stack-id={info?.id} data-photo-id={photo.id} key={`${info?`stack-${info.id}`:photo.id}:${photo.content_revision}`}>
            <div className="stack-image" style={{height:height-6-(query.group_similar?34:0)}}><Tile photo={photo} onOpen={p=>onOpen(p)} onFavorite={p=>void toggleFavorite(p)} selected={selected.has(photo.id)} selecting={selecting} onSelect={(p,e)=>void selectPhoto(p,offset,e)}/>
              {info&&<button type="button" className="stack-badge" data-stack-toggle={info.id} aria-label={info.matching>1?`+${info.matching-1} похожих`:`Серия · ${info.total}: 1 подходит под фильтры`} aria-expanded={expanded} aria-controls={expanded?`stack-panel-${info.id}`:undefined} onClick={()=>toggleStack(photo,offset)}><Layers size={14}/>{info.matching>1?`+${info.matching-1} похожих`:`Серия · ${info.total}`}</button>}
            </div>
            {info&&<button type="button" className="stack-disclosure" aria-expanded={expanded} onClick={()=>toggleStack(photo,offset)}>{expanded?<ChevronUp size={14}/>:<ChevronDown size={14}/>}<span>{expanded?'Свернуть похожие':info.matching===info.total?'Посмотреть похожие':`Посмотреть серию · ${info.matching} из ${info.total} совпали`}</span></button>}
          </article>;
        })}</div>;
      })}
    </div>}
    </div>
  </div>;
}
