import {useEffect,useLayoutEffect,useRef,useState} from 'react';
import {ChevronDown,Images,X} from 'lucide-react';
import {api,readableError} from './api';
import type {FilterOption} from './api';
import './gallery-filters.css';

export interface Filters {year:number|null;month:number|null;people:{id:number;name:string}[];place:FilterOption|null;camera:FilterOption|null}
export const emptyFilters:Filters={year:null,month:null,people:[],place:null,camera:null};
const months=['Январь','Февраль','Март','Апрель','Май','Июнь','Июль','Август','Сентябрь','Октябрь','Ноябрь','Декабрь'];
type Kind='period'|'people'|'places'|'cameras';
export default function GalleryFilters({value,onChange,oldest,onSort,size,onSize,revision,onReset,extra,hideScreenshots,onToggleHideScreenshots}:{value:Filters;onChange:(f:Filters)=>void;oldest:boolean;onSort:(b:boolean)=>void;size:number;onSize:(s:number)=>void;revision:number;onReset:()=>void;extra:boolean;hideScreenshots?:boolean;onToggleHideScreenshots?:(b:boolean)=>void}) {
 const [open,setOpen]=useState<Kind|null>(null),[search,setSearch]=useState(''),[offset,setOffset]=useState(0);
 const [options,setOptions]=useState<FilterOption[]>([]),[years,setYears]=useState<FilterOption[]>([]),[availableMonths,setMonths]=useState<FilterOption[]>([]);
 const [loading,setLoading]=useState(false),[error,setError]=useState(''),[retry,setRetry]=useState(0);
 const panel=useRef<HTMLDivElement>(null),toolbar=useRef<HTMLDivElement>(null);
 useLayoutEffect(()=>{
  if(!open||!panel.current||!toolbar.current)return;
  const position=()=>{
   const node=panel.current,anchor=toolbar.current;if(!node||!anchor)return;
   const rect=anchor.getBoundingClientRect(),below=innerHeight-rect.bottom-12,above=rect.top-12;
   const upward=below<200&&above>below;
   const height=Math.min(480,Math.max(100,upward?above:below));
   const width=Math.min(360,rect.width,innerWidth-24);
   Object.assign(node.style,{position:'fixed',width:`${width}px`,left:`${Math.max(12,Math.min(rect.left,innerWidth-width-12))}px`,top:`${upward?Math.max(12,rect.top-height):Math.max(12,Math.min(rect.bottom,innerHeight-height-12))}px`,maxHeight:`${height}px`});
  };
  position();const observer=new ResizeObserver(position);observer.observe(toolbar.current);window.addEventListener('resize',position);
  return()=>{observer.disconnect();window.removeEventListener('resize',position);};
 },[open]);
 useEffect(()=>{
  if(!open)return;
  const click=(e:PointerEvent)=>{if(!toolbar.current?.contains(e.target as Node))setOpen(null);};
  const key=(e:KeyboardEvent)=>{if(e.key==='Escape'){e.preventDefault();setOpen(null);toolbar.current?.querySelector<HTMLButtonElement>(`[data-filter="${open}"]`)?.focus();}};
  document.addEventListener('pointerdown',click);document.addEventListener('keydown',key);
  panel.current?.querySelector<HTMLInputElement|HTMLSelectElement>('input,select')?.focus();
  return()=>{document.removeEventListener('pointerdown',click);document.removeEventListener('keydown',key);};
 },[open]);
 useEffect(()=>{
  if(!open)return;let active=true;setLoading(true);setError('');setOptions([]);
  const timer=setTimeout(()=>{
   const request=open==='period'?Promise.all([api.galleryOptions({kind:'years'}),value.year?api.galleryOptions({kind:'months',year:value.year}):Promise.resolve([])]):open==='people'?api.people({search,offset,limit:100}).then(r=>r.items.map(p=>({value:String(p.id),label:p.name,count:p.photo_count}))):api.galleryOptions({kind:open,search,offset});
   request.then(result=>{if(!active)return;if(open==='period'){const [y,m]=result as FilterOption[][];setYears(y);setMonths(m);}else setOptions(result as FilterOption[]);setLoading(false);}).catch(e=>{if(active){setError(readableError(e));setLoading(false);}});
  },open==='period'?0:150);
  return()=>{active=false;clearTimeout(timer);};
 },[open,search,offset,value.year,revision,retry]);
 const change=(patch:Partial<Filters>)=>onChange({...value,...patch});
 const has=value.year||value.people.length||value.place||value.camera||extra;
 function toggle(kind:Kind){setOpen(open===kind?null:kind);setSearch('');setOffset(0);setOptions([]);setError('');}
 function choose(option:FilterOption){
  if(open==='people'){const id=Number(option.value);change({people:value.people.some(p=>p.id===id)?value.people.filter(p=>p.id!==id):[...value.people,{id,name:option.label}]});}
  else {change(open==='places'?{place:option}:{camera:option});setOpen(null);}
 }
 return <div className="gallery-toolbar filter-toolbar" ref={toolbar}>
  <div className="filter-controls">{([['period','Период',value.year?`${value.month?months[value.month-1]+' ':''}${value.year}`:'Все'],['people','Люди',value.people.length?String(value.people.length):'Все'],['places','Место',value.place?'1':'Все'],['cameras','Камера',value.camera?'1':'Все']] as const).map(([kind,label,text])=><button type="button" data-filter={kind} key={kind} aria-expanded={open===kind} aria-controls={open===kind?'gallery-filter-panel':undefined} onClick={()=>toggle(kind)}>{label}: {text}<ChevronDown size={15}/></button>)}</div>
  <div className="filter-chips" aria-label="Активные фильтры">
   {value.year&&<button type="button" className="filter-chip" aria-label={`Убрать период: ${value.month?`${months[value.month-1]} `:''}${value.year}`} onClick={()=>change({year:null,month:null})}>{value.month?`${months[value.month-1]} `:''}{value.year}<X size={14}/></button>}
   {value.people.map(p=><button type="button" className="filter-chip" key={p.id} aria-label={`Убрать человека ${p.name}`} onClick={()=>change({people:value.people.filter(x=>x.id!==p.id)})}>{p.name}<X size={14}/></button>)}
   {value.place&&<button type="button" className="filter-chip" aria-label={`Убрать место: ${value.place.label}`} onClick={()=>change({place:null})}>{value.place.label}<X size={14}/></button>}
   {value.camera&&<button type="button" className="filter-chip" aria-label={`Убрать камеру: ${value.camera.label}`} onClick={()=>change({camera:null})}>{value.camera.label}<X size={14}/></button>}
   {has&&<button type="button" className="text-button" onClick={()=>{onReset();setOpen(null);}}>Сбросить</button>}
  </div>
  <div className="gallery-view-controls">
    {onToggleHideScreenshots&&(
      <label className="hide-screenshots-toggle" title="Скрывать скриншоты в общей ленте">
        <input
          type="checkbox"
          checked={!!hideScreenshots}
          onChange={e=>onToggleHideScreenshots(e.target.checked)}
        />
        <span>Без скриншотов</span>
      </label>
    )}
    <label><span className="sr-only">Сортировка</span><select name="sort" value={oldest?'old':'new'} onChange={e=>onSort(e.target.value==='old')}><option value="new">По дате съёмки: сначала новые</option><option value="old">По дате съёмки: сначала старые</option></select></label><label className="thumbnail-size"><Images size={17}/><span className="sr-only">Размер миниатюр</span><input name="thumbnail-size" aria-label="Размер миниатюр" type="range" min="140" max="340" step="20" value={size} onChange={e=>onSize(Number(e.target.value))}/></label>
  </div>
  {open&&<div className="gallery-filter-panel" ref={panel} id="gallery-filter-panel" role="region" aria-label={`Фильтр: ${open==='period'?'Период':open==='people'?'Люди':open==='places'?'Место':'Камера'}`}>
   <div className="filter-panel-heading"><strong>{open==='period'?'Период':open==='people'?'Вместе на одном фото':open==='places'?'Место по GPS':'Устройство из EXIF'}</strong><button type="button" className="icon-button" aria-label="Закрыть фильтр" onClick={()=>{setOpen(null);toolbar.current?.querySelector<HTMLButtonElement>(`[data-filter="${open}"]`)?.focus();}}><X size={18}/></button></div>
   {open==='period'?<div className="period-fields"><label>Год<select aria-label="Год съёмки" value={value.year??''} onChange={e=>change({year:e.target.value?Number(e.target.value):null,month:null})}><option value="">Всё время</option>{years.map(y=><option key={y.value} value={y.value}>{y.label}</option>)}</select></label><label>Месяц<select aria-label="Месяц съёмки" disabled={!value.year||loading} value={value.month??''} onChange={e=>change({month:e.target.value?Number(e.target.value):null})}><option value="">Весь год</option>{availableMonths.map(m=><option key={m.value} value={Number(m.value)}>{months[Number(m.value)-1]}</option>)}</select></label></div>:<input aria-label={open==='people'?'Найти человека':open==='places'?'Найти место':'Найти камеру'} placeholder="Поиск по названию" value={search} onChange={e=>{setSearch(e.target.value);setOffset(0);}}/>}
   {loading?<p role="status">Загружаем варианты…</p>:error?<div role="alert"><p>{error}</p><button type="button" onClick={()=>setRetry(n=>n+1)}>Повторить</button></div>:open!=='period'&&<><div className="filter-option-list">{options.slice(0,100).map(o=>open==='people'?<label key={o.value}><input type="checkbox" checked={value.people.some(p=>p.id===Number(o.value))} disabled={value.people.length>=32&&!value.people.some(p=>p.id===Number(o.value))} onChange={()=>choose(o)}/><span>{o.label}</span><small>{o.count}</small></label>:<button type="button" key={o.value} aria-pressed={(open==='places'?value.place:value.camera)?.value===o.value} onClick={()=>choose(o)}><span>{o.label}</span><small>{o.count}</small></button>)}</div>{!options.length&&<p>Нет подходящих вариантов.</p>}<div className="filter-pagination">{offset>0&&<button type="button" onClick={()=>setOffset(n=>Math.max(0,n-100))}>Назад</button>}{options.length>=100&&<button type="button" onClick={()=>setOffset(n=>n+100)}>Ещё</button>}</div></>}
   {open==='places'&&<p className="filter-note">Ближайший населённый пункт в пределах 100 км. Без GPS или найденного названия место неизвестно. Данные: GeoNames, CC BY 4.0 · geonames.org.</p>}
   {open==='period'&&<p className="filter-note">Дата съёмки из EXIF, без подстановки даты файла. Используется календарная дата камеры.</p>}
  </div>}
 </div>;
}
