import {useEffect,useState} from 'react';
import {ChevronLeft,ChevronRight} from 'lucide-react';
import {api,readableError} from './api';
import type {Page,Person} from './api';

export const PAGE=48;
const nf=new Intl.NumberFormat('ru-RU');
export function Paging({offset,total,onPage,busy=false}:{offset:number;total:number;onPage:(n:number)=>void;busy?:boolean}){return total>PAGE?<div className="people-paging" aria-label="Страницы"><button type="button" aria-label="Предыдущая страница" disabled={busy||!offset} onClick={()=>onPage(Math.max(0,offset-PAGE))}><ChevronLeft size={18}/></button><span>{nf.format(offset+1)}–{nf.format(Math.min(offset+PAGE,total))} из {nf.format(total)}</span><button type="button" aria-label="Следующая страница" disabled={busy||offset+PAGE>=total} onClick={()=>onPage(offset+PAGE)}><ChevronRight size={18}/></button></div>:null;}

export function PersonPicker({value,onChange,exclude}:{value:number|null;onChange:(value:number|null,name?:string)=>void;exclude?:number}){
  const [search,setSearch]=useState('');const [offset,setOffset]=useState(0);const [page,setPage]=useState<Page<Person>|null>(null);const [error,setError]=useState('');
  useEffect(()=>{let active=true;const timer=setTimeout(()=>{api.people({search,offset,limit:PAGE}).then(p=>{if(active){setPage(p);setError('');}}).catch(e=>{if(active)setError(readableError(e));});},150);return()=>{active=false;clearTimeout(timer);};},[search,offset]);
  return <fieldset className="person-picker"><legend>Выберите человека</legend><input name="person-search" aria-label="Найти человека по имени" placeholder="Поиск по имени" value={search} onChange={e=>{setSearch(e.target.value);setOffset(0);}}/>{error&&<p role="alert">{error}</p>}<div className="person-options">{page?.items.filter(p=>p.id!==exclude).map(p=><label key={p.id}><input type="radio" name="person-choice" checked={p.id===value} onChange={()=>onChange(p.id,p.name)}/><span>{p.name}</span><small>{p.photo_count} фото</small></label>)}{page&&!page.items.some(p=>p.id!==exclude)&&<p className="muted">{exclude?'Других людей на этой странице нет. Можно создать нового ниже.':'Людей с таким именем пока нет.'}</p>}</div>{page&&<Paging offset={offset} total={page.total} onPage={setOffset}/>}</fieldset>;
}

