import {useEffect,useRef,useState} from 'react';
import {ArrowLeft,Check,ChevronLeft,ChevronRight,ImageOff,Plus,Sparkles,UserCheck,Users} from 'lucide-react';
import {api,assetUrl,fileName,readableError} from './api';
import type {Face,FaceCluster,Page,Person,PeopleChange,PeopleSummary,Photo,Preview,Suggestions} from './api';
import FaceImage from './FaceImage';
import {PinButton,type PinModel} from './Pins';
import Dialog from './Dialog';
import Gallery from './Gallery';
import Viewer from './Viewer';
import {ChoiceLabel,navigateChoices} from './NavigationChoice';
import './people.css';

const PAGE=48;
const nf=new Intl.NumberFormat('ru-RU');
function Paging({offset,total,onPage,busy=false}:{offset:number;total:number;onPage:(n:number)=>void;busy?:boolean}){return total>PAGE?<div className="people-paging" aria-label="Страницы"><button type="button" aria-label="Предыдущая страница" disabled={busy||!offset} onClick={()=>onPage(Math.max(0,offset-PAGE))}><ChevronLeft size={18}/></button><span>{nf.format(offset+1)}–{nf.format(Math.min(offset+PAGE,total))} из {nf.format(total)}</span><button type="button" aria-label="Следующая страница" disabled={busy||offset+PAGE>=total} onClick={()=>onPage(offset+PAGE)}><ChevronRight size={18}/></button></div>:null;}

function PersonPicker({value,onChange,exclude}:{value:number|null;onChange:(value:number|null,name?:string)=>void;exclude?:number}){
  const [search,setSearch]=useState('');const [offset,setOffset]=useState(0);const [page,setPage]=useState<Page<Person>|null>(null);const [error,setError]=useState('');
  useEffect(()=>{let active=true;const timer=setTimeout(()=>{api.people({search,offset,limit:PAGE}).then(p=>{if(active){setPage(p);setError('');}}).catch(e=>{if(active)setError(readableError(e));});},150);return()=>{active=false;clearTimeout(timer);};},[search,offset]);
  return <fieldset className="person-picker"><legend>Выберите человека</legend><input name="person-search" aria-label="Найти человека по имени" placeholder="Поиск по имени" value={search} onChange={e=>{setSearch(e.target.value);setOffset(0);}}/>{error&&<p role="alert">{error}</p>}<div className="person-options">{page?.items.filter(p=>p.id!==exclude).map(p=><label key={p.id}><input type="radio" name="person-choice" checked={p.id===value} onChange={()=>onChange(p.id,p.name)}/><span>{p.name}</span><small>{p.photo_count} фото</small></label>)}{page&&!page.items.some(p=>p.id!==exclude)&&<p className="muted">{exclude?'Других людей на этой странице нет. Можно создать нового ниже.':'Людей с таким именем пока нет.'}</p>}</div>{page&&<Paging offset={offset} total={page.total} onPage={setOffset}/>}</fieldset>;
}

function OtherPerson({face,source,onClose,onSaved}:{face:Face;source:Person;onClose:()=>void;onSaved:()=>void}){
  const [target,setTarget]=useState<number|null>(null);const [name,setName]=useState('');const [busy,setBusy]=useState(false);const [error,setError]=useState('');
  async function save(target:number|null,name:string|null){if(busy)return;setBusy(true);setError('');try{await api.peopleChange({action:'correct',face_id:face.id,source:source.id,target,name});onSaved();onClose();}catch(e){setError(readableError(e));}finally{setBusy(false);}}
  return <Dialog title="Другой человек" onClose={()=>{if(!busy)onClose();}} className="people-dialog"><div className="people-dialog-body">
    <div className="correction-preview"><span className="person-avatar"><FaceImage faceId={face.id}/></span><p>Кто здесь изображён?<br/><span className="muted">После сохранения оно не будет предлагаться для «{source.name}».</span></p></div>
    <fieldset disabled={busy} className="correction-fields"><PersonPicker value={target} onChange={setTarget} exclude={source.id}/><button type="button" className="primary" disabled={!target} onClick={()=>void save(target,null)}>Назначить выбранному</button>
    <form onSubmit={e=>{e.preventDefault();void save(null,name);}}><label>Новый человек<input name="correction-name" maxLength={120} value={name} onChange={e=>setName(e.target.value)} placeholder="Введите имя"/></label><button type="submit" disabled={!name.trim()}>Создать и назначить</button></form>
    <button type="button" onClick={()=>void save(null,null)}>Оставить неизвестным и отклонить</button></fieldset>
    <button type="button" disabled={busy} onClick={onClose}>Отмена</button>{error&&<p className="people-error" role="alert">{error}</p>}{busy&&<p role="status">Сохраняем…</p>}
  </div></Dialog>;
}

function cropFor(face:Face){
  const [x,y,w,h]=face.bounds;
  const side=Math.max(1,Math.min(Math.max(w,h)*1.25,face.width,face.height));
  return [
    Math.max(0,Math.min(x+w/2-side/2,face.width-side))/face.width,
    Math.max(0,Math.min(y+h/2-side/2,face.height-side))/face.height,
    side/face.width,
    side/face.height
  ];
}

function FaceEditor({initial,person,onClose,onSaved,onOpen}:{initial:Face;person:Person|null;onClose:()=>void;onSaved:()=>void;onOpen:(id:number)=>Promise<void>}){
  const [face,setFace]=useState(initial);
  const [faces,setFaces]=useState<Face[]>([]);
  const [preview,setPreview]=useState<Preview|null>(null);
  const [crop,setCrop]=useState(cropFor(initial));
  const [target,setTarget]=useState<number|null>(initial.person_id||person?.id||null);
  const [targetName,setTargetName]=useState<string>(initial.person_name||person?.name||'');
  const [name,setName]=useState('');
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  const [success,setSuccess]=useState('');
  const [portraitMode,setPortraitMode]=useState(false);
  const [previousName,setPreviousName]=useState(person?.name||'');

  useEffect(()=>{
    if(!initial.person_id)return;
    let active=true;
    api.person(initial.person_id).then(p=>{if(active)setPreviousName(p.name);}).catch(()=>{});
    return()=>{active=false;};
  },[initial.person_id]);

  useEffect(()=>{
    let active=true;
    api.peopleFaces({mode:'photo',photo_id:initial.photo_id,limit:100}).then(p=>{
      if(!active)return;
      setFaces(p.items);
      const match=p.items.find(x=>x.id===initial.id);
      if(match){
        setFace(match);
        setTarget(match.person_id);
        setTargetName(match.person_name||'');
      }
    }).catch(e=>{if(active)setError(readableError(e));});
    api.preview(initial.photo_id,2048).then(p=>{if(active)setPreview(p);}).catch(e=>{if(active)setError(readableError(e));});
    return()=>{active=false;};
  },[initial.photo_id,initial.id]);

  function select(f:Face){
    setFace(f);
    setCrop(cropFor(f));
    setTarget(f.person_id);
    setTargetName(f.person_name||'');
    setPortraitMode(false);
    setError('');
    setSuccess('');
  }

  async function run(action:()=>Promise<unknown>,closeOnSuccess=false){
    if(busy)return;
    setBusy(true);
    setError('');
    setSuccess('');
    try{
      await action();
      onSaved();
      const refreshed=await api.peopleFaces({mode:'photo',photo_id:initial.photo_id,limit:100});
      setFaces(refreshed.items);
      const updated=refreshed.items.find(x=>x.id===face.id)||face;
      setFace(updated);
      setTarget(updated.person_id);
      setTargetName(updated.person_name||'');
      setSuccess(`Сохранено: ${updated.person_name||'назначено'}`);
      if(closeOnSuccess){
        onClose();
      }
    }catch(e){
      setError(readableError(e));
    }finally{
      setBusy(false);
    }
  }

  const activeIndex=faces.findIndex(f=>f.id===face.id);
  const canPortrait=face.current&&person&&face.person_id===person.id;

  return <Dialog title={initial.current?'Лица на фотографии':'Сверка после повторного анализа'} onClose={()=>{if(!busy)onClose();}} className="face-editor"><div className="face-editor-body">
    <div className="face-editor-header-info">
      <p className="muted">{fileName(initial.path)} · {faces.length} {faces.length===1?'лицо':faces.length<5?'лица':'лиц'} на снимке</p>
      {faces.length>1&&<span className="face-editor-hint">Кликните по рамке или миниатюре лица, чтобы выбрать человека для каждого из них раздельно.</span>}
    </div>

    {!initial.current&&<><div className="people-actions"><span className="person-avatar"><FaceImage faceId={initial.id}/></span><p>{previousName?`Ранее: ${previousName}`:'Ранее сохранённое лицо и решения'}</p></div><p className="review-note">Старые решения сохранены. Сравните прежнее лицо с новым результатом на этом снимке и подтвердите связь заново. Прежние отказы и сомнения перенесутся на выбранное лицо.</p></>}

    {preview&&<div className="face-source">
      <img src={assetUrl(preview.path)} width={preview.details.width} height={preview.details.height} alt="Фотография с найденными лицами"/>
      {faces.map((f,i)=><button type="button" key={f.id} className={`face-box ${f.id===face.id?'selected':''}`} aria-label={`Выбрать лицо ${i+1}`} aria-pressed={f.id===face.id} style={{left:`${f.bounds[0]/f.width*100}%`,top:`${f.bounds[1]/f.height*100}%`,width:`${f.bounds[2]/f.width*100}%`,height:`${f.bounds[3]/f.height*100}%`}} onClick={()=>select(f)}>
        <span className="face-box-badge">{i+1}{f.person_name?`: ${f.person_name}`:''}</span>
      </button>)}
    </div>}

    <div className="face-multistrip" aria-label="Лица на этом снимке">
      {faces.map((f,i)=>{
        const isSelected=f.id===face.id;
        return <button type="button" key={f.id} className={`face-strip-card ${isSelected?'active':''}`} aria-pressed={isSelected} onClick={()=>select(f)}>
          <span className="face-strip-thumb"><FaceImage faceId={f.id}/></span>
          <div className="face-strip-info">
            <strong>Лицо #{i+1}</strong>
            <span className={f.person_name?'assigned':'unassigned'}>{f.person_name||'Не назначен'}</span>
          </div>
          {isSelected&&<span className="active-dot" title="Текущее лицо">•</span>}
        </button>;
      })}
    </div>

    {!initial.current?<button type="button" className="primary" disabled={busy||face.id===initial.id||face.person_id!==null} onClick={()=>void run(()=>api.peopleChange({action:'relink',old_face:initial.id,new_face:face.id}),true)}>Подтвердить новое лицо</button>:<>
      <div className="people-actions">
        <button type="button" disabled={busy} onClick={()=>void onOpen(face.photo_id)}>Открыть фотографию</button>
        {canPortrait&&<button type="button" onClick={()=>setPortraitMode(!portraitMode)} aria-expanded={portraitMode}>Сделать портретом</button>}
      </div>

      {portraitMode&&preview&&canPortrait?<section className="portrait-editor">
        <h3>Портрет для {person.name}</h3>
        <div className="portrait-crop">
          <img src={assetUrl(preview.path)} alt="Предпросмотр портрета" style={{width:`${100/crop[2]}%`,height:`${100/crop[3]}%`,left:`${-crop[0]/crop[2]*100}%`,top:`${-crop[1]/crop[3]*100}%`}}/>
        </div>
        <label>Масштаб<input name="crop-size" type="range" min="0.03" max="1" step="0.01" value={crop[2]*face.width/Math.min(face.width,face.height)} onChange={e=>{const side=Number(e.target.value)*Math.min(face.width,face.height);const w=side/face.width,h=side/face.height;setCrop([Math.min(crop[0],1-w),Math.min(crop[1],1-h),w,h]);}}/></label>
        <label>По горизонтали<input name="crop-x" type="range" min="0" max={Math.max(0,1-crop[2])} step="0.001" value={crop[0]} onChange={e=>setCrop([Number(e.target.value),crop[1],crop[2],crop[3]])}/></label>
        <label>По вертикали<input name="crop-y" type="range" min="0" max={Math.max(0,1-crop[3])} step="0.001" value={crop[1]} onChange={e=>setCrop([crop[0],Number(e.target.value),crop[2],crop[3]])}/></label>
        <p className="muted">Меняется только портрет в Photo Roll. Оригинал сохраняется.</p>
        <button type="button" className="primary" disabled={busy} onClick={()=>void run(()=>api.faceImage(face.id,crop,person.id))}>Сохранить портрет</button>
      </section>:<>
        <div className="face-target-banner">
          <span>Назначение для <strong>Лица #{activeIndex>=0?activeIndex+1:1}</strong>:</span>
          {face.person_name?<span className="badge-assigned"><Check size={14}/> {face.person_name}</span>:<span className="badge-unassigned">человек не назначен</span>}
        </div>

        <PersonPicker value={target} onChange={(id,name)=>{setTarget(id);setTargetName(name||'');}}/>

        <div className="people-actions">
          <button type="button" className="primary" disabled={busy||!target} onClick={()=>void run(()=>api.peopleChange({action:'decide',face_id:face.id,person_id:target!,decision:'confirmed'}))}>
            Назначить Лицу #{activeIndex>=0?activeIndex+1:1}
          </button>
          <button type="button" disabled={busy||!target} onClick={()=>void run(()=>api.peopleChange({action:'decide',face_id:face.id,person_id:target!,decision:'unsure'}))}>
            Сомневаюсь
          </button>
          <button type="button" disabled={busy||!target} onClick={()=>void run(()=>api.peopleChange({action:'decide',face_id:face.id,person_id:target!,decision:'rejected'}))}>
            Это другой человек
          </button>
        </div>

        <form className="people-create" onSubmit={e=>{e.preventDefault();if(!name.trim())return;void run(async()=>{const createdId=await api.peopleChange({action:'create',name:name.trim(),face_id:face.id});setName('');return createdId;});}}>
          <label>Новый человек<input name="new-person" maxLength={120} value={name} onChange={e=>setName(e.target.value)} placeholder="Введите имя"/></label>
          <button type="submit" disabled={busy||!name.trim()}>Создать и назначить</button>
        </form>

        <div className="people-actions secondary-actions">
          <button type="button" disabled={busy} onClick={()=>void run(()=>api.peopleChange({action:'not_face',face_id:face.id,value:!face.not_face}))}>
            {face.not_face?'Вернуть в неизвестные':'Не лицо / ошибка детектора'}
          </button>
          {face.person_id&&<button type="button" disabled={busy} onClick={()=>void run(()=>api.peopleChange({action:'remove',face_id:face.id}))}>
            Отвязать от {face.person_name||'человека'}
          </button>}
        </div>
      </>}
    </>}

    {!initial.current&&<button type="button" disabled={busy} onClick={()=>void run(()=>api.peopleChange({action:'remove',face_id:initial.id}),true)}>Убрать старую связь</button>}

    {error&&<p className="people-error" role="alert">{error}</p>}
    {success&&<p className="people-success" role="status"><Check size={16}/> {success}</p>}
    {busy&&<p role="status">Сохраняем…</p>}

    <div className="face-editor-footer">
      <button type="button" className="primary" onClick={onClose}>Готово</button>
    </div>
  </div></Dialog>;
}

export default function People({analysisStatus,onAnalyze,onAddFolder,onError,pins,initial,onCurrentChange}:{pins:PinModel;initial?:Person;analysisStatus:string;onAnalyze:()=>void;onAddFolder:()=>void;onError:(s:string)=>void;onCurrentChange:(id:number|null)=>void}){
  const [selected,setSelected]=useState<Person|null>(initial??null);
  const selectedId=selected?.id??null;
  useEffect(()=>{
    onCurrentChange(selectedId);
    return ()=>onCurrentChange(null);
  },[selectedId,onCurrentChange]);
  const [tab,setTab]=useState(initial?'feed':'people');
  const [offset,setOffset]=useState(0);
  const [revision,setRevision]=useState(0);
  const [search,setSearch]=useState('');
  const [people,setPeople]=useState<Page<Person>|null>(null);
  const [facePage,setFacePage]=useState<Page<Face>|null>(null);
  const [clusters,setClusters]=useState<FaceCluster[]|null>(null);
  const [summary,setSummary]=useState<PeopleSummary|null>(null);
  const [correction,setCorrection]=useState<Face|null>(null);
  const [includeWeak,setIncludeWeak]=useState(false);
  const [suggestions,setSuggestions]=useState<Suggestions|null>(null);
  const [after,setAfter]=useState(0);
  const [loading,setLoading]=useState(true);
  const [failure,setFailure]=useState('');
  const [editor,setEditor]=useState<Face|null>(null);
  const [modal,setModal]=useState<'create'|'rename'|'merge'|'cluster'|null>(null);
  const [activeCluster,setActiveCluster]=useState<FaceCluster|null>(null);
  const [name,setName]=useState('');
  const [target,setTarget]=useState<number|null>(null);
  const [targetName,setTargetName]=useState('');
  const [saving,setSaving]=useState(false);
  const [modalError,setModalError]=useState('');
  const [photo,setPhoto]=useState<Photo|null>(null);
  const [count,setCount]=useState(0);
  const selectedRef=useRef(selected);
  selectedRef.current=selected;

  function refresh(){setRevision(n=>n+1);void pins.refresh();}

  useEffect(()=>{
    let active=true;
    api.peopleSummary().then(p=>{if(active)setSummary(p);}).catch(e=>{if(active)setFailure(readableError(e));});
    return()=>{active=false;};
  },[revision,analysisStatus]);

  useEffect(()=>{
    let active=true;
    setLoading(true);
    setFailure('');
    const timer=setTimeout(()=>{
      const task = tab==='people'
        ? api.people({offset,limit:PAGE,search}).then(p=>{if(active)setPeople(p);})
        : tab==='clusters'
        ? api.clusters(0.65).then(c=>{if(active)setClusters(c);})
        : tab==='feed'
        ? Promise.resolve()
        : tab==='suggestions'&&selected
        ? api.suggestions(selected.id,after,includeWeak).then(p=>{if(active)setSuggestions(p);})
        : api.peopleFaces({mode:tab,offset,limit:PAGE,person_id:selected?.id}).then(p=>{if(active)setFacePage(p);});

      task.then(()=>{if(active)setLoading(false);}).catch(e=>{if(active){setFailure(readableError(e));setLoading(false);}});
    },search?180:0);
    return()=>{active=false;clearTimeout(timer);};
  },[tab,offset,search,selected?.id,revision,after,includeWeak,analysisStatus]);

  useEffect(()=>{
    if(!selectedRef.current)return;
    let active=true;
    api.person(selectedRef.current.id).then(current=>{if(active)setSelected(current);}).catch(e=>{if(active)onError(readableError(e));});
    return()=>{active=false;};
  },[revision]);

  function switchTab(next:string){setTab(next);setOffset(0);setAfter(0);setIncludeWeak(false);setSearch('');setFailure('');}
  function openPerson(person:Person){setSelected(person);switchTab('feed');}
  async function openPhoto(id:number){try{const value=await api.photo(id);setEditor(null);setPhoto(value);}catch(e){onError(readableError(e));}}

  async function change(change:PeopleChange){
    setSaving(true);
    setModalError('');
    try{
      const id=await api.peopleChange(change);
      if(change.action==='rename'&&selected)setSelected({...selected,name:change.name.trim()});
      if(change.action==='merge'){setSelected(null);switchTab('people');}
      setModal(null);
      refresh();
      return id;
    }catch(e){
      setModalError(readableError(e));
    }finally{
      setSaving(false);
    }
  }

  function openClusterNaming(c:FaceCluster){
    setActiveCluster(c);
    setName('');
    setTarget(null);
    setTargetName('');
    setModalError('');
    setModal('cluster');
  }

  const tabs=selected
    ?[['feed','Фотографии'],['person','Исправить лица'],['suggestions','Предложения'],['unsure','Сомнения'],['rejected','Отказы'],['review','Сверка']]
    :[['people','Все люди'],['clusters',`Группы похожих${clusters?.length?` · ${clusters.length}`:''}`],['unknown',`Неизвестные${summary?` · ${summary.unknown}`:''}`],['not_face','Не лица'],['review',`Нужна сверка${summary?` · ${summary.review}`:''}`]];

  const list=tab==='suggestions'?suggestions?.items:facePage?.items;
  const busyAnalysis=['starting','running','pausing','paused','cancelling'].includes(analysisStatus);

  return <section className="people-section" aria-label="Люди">
    <div className="people-heading">
      {selected?<><button type="button" className="icon-button" aria-label="Ко всем людям" onClick={()=>{setSelected(null);switchTab('people');}}><ArrowLeft size={20}/></button><div className="person-avatar"><FaceImage faceId={selected.portrait_face} file={selected.portrait_file}/></div><div className="person-title"><h1>{selected.name}</h1><p className="muted">{nf.format(selected.photo_count)} фото{selected.review_count?` · ${selected.review_count} требуют сверки`:''}</p></div><div className="people-actions"><PinButton kind="person" id={selected.id} model={pins}/><button type="button" onClick={()=>{setName(selected.name);setModalError('');setModal('rename');}}>Изменить имя</button><button type="button" onClick={()=>{setTarget(null);setTargetName('');setModalError('');setModal('merge');}}>Объединить</button></div></>:<><div><h1>Люди</h1><p className="muted">Имена и совпадения подтверждаете вы.</p></div><button type="button" onClick={()=>{setName('');setModalError('');setModal('create');}}><Plus size={18}/>Создать человека</button></>}
    </div>

    <div className="people-tabs navigation-choices" role="group" aria-label="Подборки людей" onKeyDown={navigateChoices}>
      {tabs.map(([key,label])=><button type="button" key={key} aria-pressed={tab===key} onClick={()=>switchTab(key)}><ChoiceLabel>{label}</ChoiceLabel></button>)}
      <button type="button" onClick={refresh}>Обновить</button>
    </div>

    {tab==='people'&&<label className="people-search">Поиск по имени<input name="people-search" value={search} onChange={e=>{setSearch(e.target.value);setOffset(0);}}/></label>}

    {tab==='feed'&&selected?<><p className="people-hint">Портрет и принадлежность лиц можно изменить во вкладке «Исправить лица».</p><Gallery query={{search:'',favorite_only:false,oldest_first:false,root_id:null,person_id:selected.id}} revision={revision} size={210} onOpen={setPhoto} onCount={setCount} onError={onError} onAddFolder={onAddFolder}/><span className="sr-only">В ленте {count} фото</span></>:<div className="people-scroll">
      {tab==='suggestions'&&<div className="suggestion-controls"><p className="people-hint">Профиль: {suggestions?.reference_count||0} подтверждённых лиц, отказов для сравнения: {suggestions?.negative_count||0}. Сходство — не вероятность личности. Каждое совпадение проверяете вы.</p><label><input type="checkbox" name="weak-suggestions" checked={includeWeak} onChange={e=>{setIncludeWeak(e.target.checked);setAfter(0);}}/>Показать также слабые совпадения</label>{includeWeak&&<p className="review-note">Расширенный просмотр: здесь могут быть посторонние люди и ошибки детектора.</p>}</div>}

      {tab==='clusters'&&<div className="clusters-intro">
        <p className="people-hint">Photo Roll автоматически группирует похожие неразмеченные лица по сходству нейросетевых признаков. Назовите человека — и вся группа снимков свяжется в один клик.</p>
      </div>}

      {loading?<div className="empty-state" role="status">Открываем людей…</div>:failure?<div className="empty-state" role="alert"><ImageOff size={36}/><h2>Не удалось открыть раздел</h2><p>{failure}</p><button type="button" onClick={refresh}>Повторить</button></div>:tab==='people'&&people?.items.length?<><div className="people-grid">{people.items.map(p=><button type="button" className="person-card" key={p.id} onClick={()=>openPerson(p)}><span className="person-portrait"><FaceImage faceId={p.portrait_face} file={p.portrait_file}/></span><strong>{p.name}</strong><span>{nf.format(p.photo_count)} фото</span>{p.review_count>0&&<small>Нужна сверка: {p.review_count}</small>}</button>)}</div><Paging offset={offset} total={people.total} onPage={setOffset}/></>:tab==='clusters'&&clusters?.length?<div className="clusters-grid">
        {clusters.map(c=><div className="cluster-card" key={c.id}>
          <div className="cluster-avatar-stack">
            <span className="person-portrait cluster-portrait"><FaceImage faceId={c.representative_face_id}/></span>
            <span className="cluster-badge-count">{c.count} фото</span>
          </div>
          <div className="cluster-body">
            <strong>Группа #{c.id}</strong>
            <span className="muted">{c.photo_ids.length} {c.photo_ids.length===1?'снимок':c.photo_ids.length<5?'снимка':'снимков'} · {c.count} {c.count===1?'лицо':c.count<5?'лица':'лиц'}</span>
            <button type="button" className="primary cluster-identify-btn" onClick={()=>openClusterNaming(c)}>
              <Sparkles size={16}/> Кто это?
            </button>
          </div>
        </div>)}
      </div>:tab!=='people'&&tab!=='clusters'&&list?.length?<>
        {tab==='suggestions'&&<p className="people-hint">Проверено в этой части: {suggestions?.examined}. Прошло фильтр: {suggestions?.eligible}. Подтвердите только подходящие лица.</p>}
        <div className="face-grid">{list.map(f=><div className="face-card" key={f.id}><button type="button" className="face-open" onClick={()=>setEditor(f)}><span className="sr-only">Проверить лицо {f.id}: </span><span className="person-portrait"><FaceImage faceId={f.id}/></span><span>{fileName(f.path)}</span>{f.score!==null&&<small>Сходство: {f.score.toFixed(3)}</small>}{!f.current&&<small>Требуется сверка</small>}</button>{selected&&f.current&&tab==='suggestions'&&<div className="face-decisions">{(['confirmed','unsure','rejected'] as const).map((decision,i)=><button type="button" key={decision} disabled={saving} onClick={()=>{if(decision==='rejected'){setCorrection(f);return;}setSaving(true);void api.peopleChange({action:'decide',face_id:f.id,person_id:selected.id,decision}).then(refresh).catch(e=>onError(readableError(e))).finally(()=>setSaving(false));}}>{['Это он / она','Сомневаюсь','Другой человек'][i]}</button>)}</div>}</div>)}</div>
        {tab!=='suggestions'&&facePage&&<Paging offset={offset} total={facePage.total} onPage={setOffset}/>}</>:<div className="empty-state"><Users size={42}/><h2>{tab==='people'?'Людей пока нет':tab==='clusters'?'Группы похожих лиц не найдены':tab==='review'?'Сверка не требуется':tab==='suggestions'?'Убедительных предложений в этой части нет':tab==='not_face'?'Отмеченных ошибок детектора нет':tab==='unsure'?'Нет отложенных решений':tab==='rejected'?'Нет отклонённых совпадений':'Неизвестных лиц пока нет'}</h2><p>{tab==='people'?(search?'Попробуйте другое имя.':'Откройте группы похожих лиц или неизвестные лица и задайте имя человеку.'):tab==='clusters'?'Когда медиатека просканирована, Photo Roll находит скопления лиц высокой схожести. Если лиц мало или все уже названы, здесь пусто.':tab==='review'?'Если снимок или геометрия изменятся, старые связи будут доступны здесь для подтверждения.':tab==='suggestions'?(suggestions?.reference_count?'Можно проверить следующую часть или включить слабые совпадения. Если встретилась игрушка, откройте лицо и отметьте ошибку детектора.':'Сначала назначьте человеку хотя бы одно актуальное лицо с сохранёнными признаками.'):tab==='not_face'?'Отмеченные ошибки можно открыть и вернуть в неизвестные.':summary?.photos===0?'Сначала подключите папку с фотографиями.':busyAnalysis?'Анализ ещё идёт или приостановлен. Готовые результаты появляются после обновления.':summary?.analyzed===0?'Запустите анализ лиц в разделе «Сканирование».':`Обработано снимков: ${summary?.analyzed||0}. В доступных результатах нет лиц для этой подборки.`}</p>{summary?.photos===0?<button type="button" onClick={onAddFolder}>Добавить папку</button>:!selected&&tab!=='review'&&<button type="button" onClick={onAnalyze}>{busyAnalysis?'Открыть ход анализа':'Анализ лиц'}</button>}</div>}
      {tab==='suggestions'&&suggestions?.next!==null&&suggestions?.next!==undefined&&<button type="button" onClick={()=>setAfter(suggestions.next!)}>Следующая часть лиц</button>}
    </div>}

    {correction&&selected&&<OtherPerson face={correction} source={selected} onClose={()=>setCorrection(null)} onSaved={refresh}/>}
    {editor&&<FaceEditor initial={editor} person={selected} onClose={()=>setEditor(null)} onSaved={refresh} onOpen={openPhoto}/>}

    {modal&&<Dialog title={modal==='create'?'Создать человека':modal==='rename'?'Изменить имя':modal==='merge'?'Объединить людей':'Кто этот человек?'} onClose={()=>{if(!saving)setModal(null);}} className="people-dialog"><div className="people-dialog-body">
      {modal==='cluster'&&activeCluster?<div className="cluster-naming-modal">
        <div className="cluster-preview-header">
          <span className="person-avatar"><FaceImage faceId={activeCluster.representative_face_id}/></span>
          <div>
            <strong>Группа из {activeCluster.count} {activeCluster.count===1?'фото':'фотографий'}</strong>
            <p className="muted">Вся группа снимков будет сразу привязана к выбранному человеку.</p>
          </div>
        </div>

        <form onSubmit={e=>{
          e.preventDefault();
          if(!name.trim())return;
          void change({action:'batch_assign',face_ids:activeCluster.face_ids,person_id:null,name:name.trim()});
        }}>
          <label>Новый человек<input name="cluster-new-name" autoFocus maxLength={120} value={name} onChange={e=>setName(e.target.value)} placeholder="Введите имя"/></label>
          <button type="submit" className="primary" disabled={saving||!name.trim()}>Создать и назначить всем {activeCluster.count} фото</button>
        </form>

        <div className="cluster-or-divider"><span>или выберите существующего</span></div>

        <PersonPicker value={target} onChange={(id,n)=>{setTarget(id);setTargetName(n||'');}}/>
        <button type="button" className="primary" disabled={saving||!target} onClick={()=>void change({action:'batch_assign',face_ids:activeCluster.face_ids,person_id:target,name:null})}>
          Назначить человеку {targetName||''}
        </button>
      </div>:modal==='merge'&&selected?<><p>Все подтверждённые лица «{selected.name}» будут перенесены выбранному человеку. Ошибочные назначения можно исправить отдельно.</p><PersonPicker value={target} onChange={(id,name)=>{setTarget(id);setTargetName(name||'');}} exclude={selected.id}/><button type="button" className="primary" disabled={saving||!target} onClick={()=>void change({action:'merge',source:selected.id,target:target!})}>Объединить с {targetName||'выбранным человеком'}</button></>:<form onSubmit={e=>{e.preventDefault();void change(modal==='create'?{action:'create',name,face_id:null}:{action:'rename',person_id:selected!.id,name});}}><label>Имя<input name="person-name" autoFocus maxLength={120} value={name} onChange={e=>setName(e.target.value)}/></label><button type="submit" className="primary" disabled={saving||!name.trim()}>{modal==='create'?'Создать':'Сохранить'}</button></form>}
      {modalError&&<p role="alert" className="people-error">{modalError}</p>}
    </div></Dialog>}

    {photo&&<Viewer photo={photo} query={{search:'',favorite_only:false,oldest_first:false,root_id:null,person_id:selected?.id}} onClose={()=>setPhoto(null)} onChanged={refresh} onError={onError}/>}
  </section>;
}
