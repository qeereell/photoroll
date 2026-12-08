import {useCallback, useEffect, useRef, useState} from 'react';
import {ArrowLeft, ArrowRight, CalendarDays, GripVertical, Pin as PinIcon, PinOff} from 'lucide-react';
import {api, assetUrl, readableError} from './api';
import type {PinItem, PinKind, PinChange} from './api';
import FaceImage from './FaceImage';
import Dialog from './Dialog';
import './pins.css';

export function usePins(ready:boolean, revision:number, onError:(message:string)=>void) {
  const [items,setItems]=useState<PinItem[]>([]);
  const [busy,setBusy]=useState(false);
  const writing=useRef(false);
  const generation=useRef(0);
  const refresh=useCallback(async()=>{
    const request=++generation.current;
    try {
      const next=await api.pins();
      if(request===generation.current)setItems(next);
    } catch(error) { if(request===generation.current)onError(readableError(error)); }
  },[onError]);
  useEffect(()=>{
    if(ready)void refresh();
    return ()=>{generation.current++;};
  },[ready,revision,refresh]);
  async function change(kind:PinKind, update:PinChange) {
    if(writing.current)return;
    writing.current=true;
    setBusy(true);
    try { await api.pinChange(kind,update); }
    catch(error){onError(readableError(error));}
    finally { await refresh(); writing.current=false; setBusy(false); }
  }
  return {items,busy,refresh,change};
}
export type PinModel=ReturnType<typeof usePins>;

export function PinButton({kind,id,model}:{kind:PinKind;id:number;model:PinModel}) {
  const pin=model.items.find(p=>p.kind===kind&&p.id===id);
  return <button type="button" disabled={model.busy} aria-pressed={!!pin}
    onClick={()=>void model.change(kind,pin?{action:'remove',token:pin.token}:{action:'add',id})}>
    {pin?<PinOff size={16}/>:<PinIcon size={16}/>} {pin?'Открепить':'Закрепить'}
  </button>;
}

export function EventCover({id}:{id:number|null}) {
  const [src,setSrc]=useState('');
  useEffect(()=>{
    let active=true;
    setSrc('');
    if(id!==null)void api.preview(id,512).then(p=>{if(active)setSrc(assetUrl(p.path));}).catch(()=>{});
    return ()=>{active=false;};
  },[id]);
  return src?<img src={src} alt="" onError={()=>setSrc('')}/>:<CalendarDays aria-hidden="true"/>;
}

function PinLink({item,onOpen,current=false}:{item:PinItem;onOpen:(item:PinItem)=>void;current?:boolean}) {
  const ref=useRef<HTMLButtonElement>(null);
  const [visible,setVisible]=useState(false);
  useEffect(()=>{
    const node=ref.current;
    if(!node)return;
    const observer=new IntersectionObserver(entries=>{
      if(entries.some(entry=>entry.isIntersecting)){setVisible(true);observer.disconnect();}
    },{rootMargin:'80px'});
    observer.observe(node);
    return ()=>observer.disconnect();
  },[]);
  return <button ref={ref} type="button" className="pin-link" aria-current={current?'page':undefined} title={item.name} onClick={()=>onOpen(item)}>
    <span className={'pin-image '+item.kind}>{visible&&(item.kind==='event'
      ?<EventCover key={item.image_id} id={item.image_id}/>
      :<FaceImage key={item.portrait_file??item.image_id} faceId={item.image_id} file={item.portrait_file}/>)}</span>
    <span className="pin-name">{item.name}</span>
  </button>;
}

export function PinSidebar({items,onOpen,currentToken}:{items:PinItem[];onOpen:(item:PinItem)=>void;currentToken?:string}) {
  if(!items.length)return null;
  return <section className="pin-sidebar" aria-label="Закреплено"><h2>Закреплено</h2>
    {items.map(item=><PinLink key={item.token} item={item} onOpen={onOpen} current={item.token===currentToken}/>)}</section>;
}

export function PinRow({kind,model,onOpen}:{kind:PinKind;model:PinModel;onOpen:(item:PinItem)=>void}) {
  const items=model.items.filter(p=>p.kind===kind);
  const [editing,setEditing]=useState<string|null>(null);
  const [over,setOver]=useState<string|null>(null);
  const origin=useRef<{x:number;y:number}|null>(null);
  const dragged=useRef(false);
  const index=items.findIndex(p=>p.token===editing);
  function move(token:string,target?:string) {
    if(model.busy)return;
    if(target&&target!==token){
      const grip=document.querySelector<HTMLButtonElement>('[data-pin="'+token+'"] .pin-grip');
      void model.change(kind,{action:'move',token,target}).then(()=>requestAnimationFrame(()=>{
        if(grip?.isConnected&&document.activeElement===document.body)grip.focus();
      }));
    }
    setEditing(null);
  }
  function hit(x:number,y:number) {
    return document.elementFromPoint(x,y)?.closest<HTMLElement>('[data-pin-kind="'+kind+'"]')?.dataset.pin;
  }
  if(!items.length)return null;
  const title=kind==='person'?'Закреплённые люди':'Закреплённые события';
  return <section className="pin-row" aria-label={title}><h2>{title}</h2><div className="pin-strip">
    {items.map((item,i)=><div key={item.token} data-pin={item.token} data-pin-kind={kind} className={'pin-card'+(over===item.token?' pin-target':'')}>
      <PinLink item={item} onOpen={onOpen}/>
      {items.length>1&&<button type="button" className="pin-grip" aria-disabled={model.busy}
        aria-label={'Порядок: '+item.name} aria-description={'Позиция '+(i+1)+' из '+items.length+'. Стрелки влево и вправо меняют порядок.'} title="Изменить порядок · ← →"
        onPointerDown={e=>{
          if(e.button!==0)return;
          origin.current={x:e.clientX,y:e.clientY};dragged.current=false;
          e.currentTarget.setPointerCapture(e.pointerId);
        }}
        onPointerMove={e=>{
          if(!origin.current)return;
          if(Math.hypot(e.clientX-origin.current.x,e.clientY-origin.current.y)>4)dragged.current=true;
          if(dragged.current)setOver(hit(e.clientX,e.clientY)??null);
        }}
        onPointerUp={e=>{
          if(origin.current&&dragged.current)move(item.token,hit(e.clientX,e.clientY));
          origin.current=null;setOver(null);
        }}
        onPointerCancel={()=>{origin.current=null;dragged.current=false;setOver(null);}}
        onClick={e=>{if(e.detail===0||!dragged.current)setEditing(item.token);dragged.current=false;}}
        onKeyDown={e=>{
          if(e.key==='ArrowLeft'||e.key==='ArrowRight'){
            e.preventDefault();move(item.token,items[i+(e.key==='ArrowLeft'?-1:1)]?.token);
          }
        }}><GripVertical size={16}/></button>}
    </div>)}</div>
    {index>=0&&<Dialog title={'Порядок закреплений · '+items[index].name} onClose={()=>setEditing(null)}>
      <div className="dialog-actions"><button disabled={index===0} onClick={()=>move(items[index].token,items[index-1]?.token)}><ArrowLeft size={16}/>Раньше</button>
      <button disabled={index===items.length-1} onClick={()=>move(items[index].token,items[index+1]?.token)}>Позже<ArrowRight size={16}/></button></div>
    </Dialog>}
  </section>;
}
