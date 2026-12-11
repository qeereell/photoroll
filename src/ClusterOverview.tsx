import {useRef,useState} from 'react';
import {ChevronRight,Sparkles} from 'lucide-react';
import {fileName} from './api';
import type {ClusterOverview as Overview,FaceCluster,NamedMatch} from './api';
import FaceImage from './FaceImage';
import {PAGE,Paging} from './PersonPicker';

const format=new Intl.NumberFormat('ru-RU');

export default function ClusterOverview({overview,onProfile,onGroup}:{
  overview:Overview;onProfile:(person:NamedMatch)=>void;onGroup:(group:FaceCluster)=>void;
}){
  const [expanded,setExpanded]=useState(false);
  const [offset,setOffset]=useState(0);
  const summary=useRef<HTMLElement>(null);
  const singles=overview.groups.filter(group=>group.count===1);
  const groups=overview.groups.filter(group=>group.count>1);
  const page=Math.min(offset,Math.max(0,Math.floor((singles.length-1)/PAGE)*PAGE));

  return <div className="cluster-overview">
    {overview.profiles.length>0&&<section aria-labelledby="cluster-profiles-title">
      <h2 id="cluster-profiles-title">Предложения по людям</h2>
      <div className="cluster-profile-list">
        {overview.profiles.map(({person,representative_face_id,face_count,photo_count})=>
          <button type="button" className="cluster-profile" key={person.id} data-profile-id={person.id}
            onClick={()=>onProfile(person)}>
            <span className="cluster-list-portrait"><FaceImage faceId={representative_face_id}/></span>
            <span className="cluster-list-label"><strong>Возможно, это {person.name}</strong>
              <span className="muted">{format.format(photo_count)} фото · Лиц: {format.format(face_count)}</span>
            </span>
            <ChevronRight size={18} aria-hidden="true"/>
          </button>)}
      </div>
    </section>}
    {singles.length>0&&<details className="cluster-singles" onToggle={event=>setExpanded(event.currentTarget.open)}>
      <summary ref={summary}>
        <ChevronRight size={18} aria-hidden="true"/>
        <span>Одиночные лица</span><span className="muted">{format.format(singles.length)}</span>
      </summary>
      {expanded&&<div className="cluster-singles-body">
        <div className="cluster-profile-list">
          {singles.slice(page,page+PAGE).map(group=><button type="button" className="cluster-single"
            key={group.representative_face_id} data-face-id={group.representative_face_id} onClick={()=>onGroup(group)}>
            <span className="cluster-list-portrait"><FaceImage faceId={group.representative_face_id}/></span>
            <span className="cluster-list-label"><span className="sr-only">Проверить лицо: </span>
              <strong>{fileName(group.representative_path)}</strong>
            </span>
          </button>)}
        </div>
        <Paging offset={page} total={singles.length} onPage={value=>{
          setOffset(value);
          summary.current?.focus();
        }}/>
      </div>}
    </details>}
    {groups.length>0&&<section aria-labelledby="cluster-review-title">
      <h2 id="cluster-review-title">Нужна проверка</h2>
      <div className="clusters-grid">
        {groups.map(group=><div className="cluster-card" key={group.representative_face_id} data-group-id={group.id}>
          <div className="cluster-avatar-stack">
            <span className="person-portrait cluster-portrait"><FaceImage faceId={group.representative_face_id}/></span>
          </div>
          <div className="cluster-body">
            <strong>{group.candidate?.name??(group.mixed?'Проверьте состав группы':'Похожие лица')}</strong>
            <span className="muted">{format.format(group.photo_ids.length)} фото · Лиц: {format.format(group.count)}</span>
            <button type="button" className="primary cluster-identify-btn" onClick={()=>onGroup(group)}>
              <Sparkles size={16}/> Проверить группу
            </button>
          </div>
        </div>)}
      </div>
    </section>}
  </div>;
}
