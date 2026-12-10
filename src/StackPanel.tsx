import {useEffect,useRef,useState} from 'react';
import {useVirtualizer} from '@tanstack/react-virtual';
import {ChevronUp,Layers} from 'lucide-react';
import {api,readableError} from './api';
import type {Photo,Query,StackInfo} from './api';
import {Tile} from './Gallery';
import LinkPortraitDialog from './LinkPortraitDialog';

export default function StackPanel({info,query,revision,onOpen,onClose,onChanged,onError,selected,selecting,onTogglePhoto,onToggleSeries}:{info:StackInfo;query:Omit<Query,'offset'|'limit'>;revision:number;onOpen:(p:Photo,stackId:number)=>void;onClose:()=>void;onChanged:()=>void;onError:(e:string)=>void;selected:Set<number>;selecting:boolean;onTogglePhoto:(p:Photo)=>void;onToggleSeries:(ids:number[])=>void}){
 const [photos,setPhotos]=useState<Photo[]>([]),[matches,setMatches]=useState(new Set<number>()),[cover,setCover]=useState(info.cover_id),[failure,setFailure]=useState(''),[busy,setBusy]=useState(false),[reload,setReload]=useState(0);
 const [originals,setOriginals]=useState<Photo[]>([]);
 const [linking,setLinking]=useState(false);
 const candidates=originals.filter(photo=>!photo.portrait_other_id);
 const originalIds=originals.map(photo=>photo.id);
 const scroller=useRef<HTMLDivElement>(null);const key=JSON.stringify(query);
 const [width,setWidth]=useState(800);const columns=Math.max(1,Math.floor(width/210));
 const virtual=useVirtualizer({count:Math.ceil(photos.length/columns),getScrollElement:()=>scroller.current,estimateSize:()=>matchMedia("(pointer:coarse)").matches?280:244,overscan:1});
 useEffect(()=>{const n=scroller.current;if(!n)return;const o=new ResizeObserver(e=>setWidth(e[0].contentRect.width));o.observe(n);return()=>o.disconnect();},[]);
 useEffect(()=>{virtual.measure();},[columns,virtual]);
 useEffect(()=>{let active=true;setPhotos([]);setFailure('');
  const base={search:'',favorite_only:false,oldest_first:query.oldest_first,root_id:null,group_similar:false,stack_id:info.id,offset:0,limit:100};
  const filtered={...query,group_similar:false,collapse_portraits:false,stack_id:info.id,offset:0,limit:100};
  Promise.all([api.photos(base),api.photos(filtered)]).then(async ([all,matching])=>{
    const visible=all.items.some(photo=>photo.portrait_other_id)
      ?await api.photos({...base,collapse_portraits:true}):all;
    if(active){
      const byId=new Map(matching.items.map(photo=>[photo.id,photo]));
      // When only a linked variant matches, show those pixels in the expanded stack.
      const frames=query.search_content&&query.search.trim()
        ?visible.items.map(photo=>byId.has(photo.id)?photo:byId.get(photo.portrait_other_id??0)??photo)
        :visible.items;
      setOriginals(all.items);
      setPhotos(frames);
      setMatches(new Set(byId.keys()));
      setCover(info.cover_id);
    }
  }).catch(e=>{if(active)setFailure(readableError(e));});return()=>{active=false;};
 },[info.id,info.cover_id,key,reload,revision]);
 async function toggleFavorite(photo:Photo){try{const updated=await api.favorite(photo.id,!photo.favorite);setPhotos(prev=>prev.map(p=>p.id===photo.id?updated:p));onChanged();}catch(e){onError(readableError(e));}}
 async function change(action:'cover'|'exclude'|'dissolve',id:number|null=null){setBusy(true);try{await api.stackChange(info.id,action,id);if(action==='cover'){setCover(id!);onChanged();}else{onClose();onChanged();}}catch(e){onError(readableError(e));}finally{setBusy(false);}}
 return <section className="stack-panel" aria-label="Похожие снимки" aria-busy={busy}>
  <div className="stack-panel-heading"><Layers size={18}/><div><h3>Похожие снимки · {info.total}</h3><p>{info.matching===info.total?'Можно выбрать обложку':`${info.matching} из ${info.total} подходят под фильтры. Остальные отмечены.`}</p>
   {candidates.length>=2&&<button type="button" className="text-button portrait-link-button" disabled={busy||!photos.length} onClick={()=>setLinking(true)}>Связать версии портрета</button>}
  </div><button type="button" onClick={onClose}>Свернуть<ChevronUp size={16}/></button></div>
  {failure?<div role="alert">{failure}<button type="button" onClick={()=>setReload(n=>n+1)}>Повторить</button></div>:!photos.length?<p role="status">Открываем серию…</p>:null}
  <div className="stack-members" ref={scroller} tabIndex={0} aria-label="Все кадры серии">
   <div style={{height:virtual.getTotalSize(),position:'relative'}}>{virtual.getVirtualItems().map(row=><div key={row.key} className="stack-member-row" style={{transform:`translateY(${row.start}px)`,gridTemplateColumns:`repeat(${columns},minmax(0,1fr))`}}>{photos.slice(row.index*columns,(row.index+1)*columns).map((photo,index)=><article key={photo.id} className={`stack-member ${cover===photo.id?'is-cover':''}`} data-photo-id={photo.id}>
    <Tile photo={photo} onOpen={p=>onOpen(p,info.id)} onFavorite={p=>void toggleFavorite(p)} selecting={selecting} selected={selected.has(photo.id)} onSelect={p=>onTogglePhoto(p)}/>
    <div className="stack-member-caption"><span>{cover===photo.id?'Обложка':`Фото ${row.index*columns+index+1} из ${photos.length}`}</span>{!matches.has(photo.id)&&!matches.has(photo.portrait_other_id??0)&&<strong>Вне фильтров</strong>}</div>
    <div className="stack-member-actions"><button type="button" disabled={busy||cover===photo.id} onClick={()=>void change('cover',photo.id)}>{cover===photo.id?'В ленте':'Сделать обложкой'}</button><button type="button" disabled={busy} onClick={()=>void change('exclude',photo.id)}>Исключить</button></div>
   </article>)}</div>)}</div>
  </div>
  <div className="stack-panel-footer"><span>Все оригиналы сохранены. Группировка меняет только отображение.</span><button type="button" disabled={busy||!photos.length} onClick={()=>onToggleSeries(originalIds)}>{originalIds.length&&originalIds.every(id=>selected.has(id))?'Снять выбор серии':'Выбрать всю серию · '+originalIds.length}</button><button type="button" disabled={busy} onClick={()=>void change('dissolve')}>Разгруппировать</button></div>
  {linking&&<LinkPortraitDialog stackId={info.id} photos={candidates} onClose={()=>setLinking(false)} onLinked={()=>{setLinking(false);setReload(n=>n+1);onChanged();}}/>}
 </section>;
}
