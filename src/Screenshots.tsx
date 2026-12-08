import {useEffect,useState,useCallback} from 'react';
import {Crop,Monitor,Smartphone,Sparkles,Trash2,RotateCcw,CheckSquare,Square,XCircle,Image} from 'lucide-react';
import {api,assetUrl,fileName,readableError} from './api';
import type {ScreenshotItem,ScreenshotPage,CategoryCounts,Photo} from './api';
import Dialog from './Dialog';
import './screenshots.css';

interface ScreenshotsProps {
  onOpenPhoto:(photo:Photo,category:string)=>void;
  revision:number;
  onUpdateCount?:()=>void;
  onError:(message:string)=>void;
}

const nf=new Intl.NumberFormat('ru-RU');

export default function Screenshots({onOpenPhoto,onUpdateCount,onError,revision}:ScreenshotsProps){
  const [category,setCategory]=useState<string>('all');
  const [data,setData]=useState<ScreenshotPage>({
    total:0,
    offset:0,
    items:[],
    count_by_category:{all:0,pc_windows:0,mobile_ios:0,mobile_android:0,other:0}
  });
  const [loading,setLoading]=useState(true);
  const [selected,setSelected]=useState<Set<number>>(new Set());
  const [trashConfirm,setTrashConfirm]=useState<number[]|null>(null);
  const [thumbnails,setThumbnails]=useState<Record<number,string>>({});

  const loadData=useCallback(async(cat:string)=>{
    setLoading(true);
    try{
      const res=await api.screenshotList(cat==='all'?undefined:cat,0,200);
      setData(res);
      setSelected(new Set());
    }catch(err){
      onError(readableError(err));
    }finally{
      setLoading(false);
    }
  },[onError]);

  useEffect(()=>{
    loadData(category);
  },[category,loadData,revision]);

  // Preload thumbnails
  useEffect(()=>{
    let active=true;
    for(const item of data.items){
      const id=item.photo.id;
      if(!thumbnails[id]){
        api.preview(id,512).then(prev=>{
          if(active){
            setThumbnails(curr=>({...curr,[id]:assetUrl(prev.path)}));
          }
        }).catch(()=>{});
      }
    }
    return ()=>{active=false;};
  },[data.items,thumbnails]);

  function toggleSelect(id:number,e:React.MouseEvent|React.ChangeEvent){
    e.stopPropagation();
    setSelected(prev=>{
      const next=new Set(prev);
      if(next.has(id)){
        next.delete(id);
      }else{
        next.add(id);
      }
      return next;
    });
  }

  function selectAll(){
    if(selected.size===data.items.length){
      setSelected(new Set());
    }else{
      setSelected(new Set(data.items.map(i=>i.photo.id)));
    }
  }

  async function handleAction(photoId:number,action:'mark_not_screenshot'|'reset_auto'){
    try{
      await api.screenshotAction(photoId,action);
      setData(prev=>({
        ...prev,
        total:prev.total>0?prev.total-1:0,
        items:prev.items.filter(i=>i.photo.id!==photoId)
      }));
      onUpdateCount?.();
    }catch(err){
      onError(readableError(err));
    }
  }

  async function executeTrash(ids:number[]){
    try{
      const res=await api.screenshotBatchTrash(ids);
      const deletedSet=new Set(res.deleted_ids);
      setData(prev=>({
        ...prev,
        total:Math.max(0,prev.total-res.deleted_ids.length),
        items:prev.items.filter(i=>!deletedSet.has(i.photo.id))
      }));
      setSelected(new Set());
      setTrashConfirm(null);
      onUpdateCount?.();
      if(res.errors.length>0){
        onError(`Не удалось переместить некоторые файлы: ${res.errors.join(', ')}`);
      }
    }catch(err){
      onError(readableError(err));
    }
  }

  const counts:CategoryCounts=data.count_by_category;
  const mobileCount=(counts.mobile_ios||0)+(counts.mobile_android||0);

  return (
    <div className="screenshots-view">
      <div className="screenshots-header">
        <div className="screenshots-header-title">
          <h1>Скриншоты</h1>
          <span className="count-badge">{nf.format(data.total)} снимков</span>
        </div>

        <div className="screenshots-tabs">
          <button
            type="button"
            className={`screenshots-tab ${category==='all'?'active':''}`}
            onClick={()=>setCategory('all')}
          >
            Все
            <span className="screenshots-tab-badge">{nf.format(counts.all||0)}</span>
          </button>
          <button
            type="button"
            className={`screenshots-tab ${category==='pc_windows'?'active':''}`}
            onClick={()=>setCategory('pc_windows')}
          >
            <Monitor size={15}/>
            ПК (Windows)
            <span className="screenshots-tab-badge">{nf.format(counts.pc_windows||0)}</span>
          </button>
          <button
            type="button"
            className={`screenshots-tab ${category==='mobile'?'active':''}`}
            onClick={()=>setCategory('mobile')}
          >
            <Smartphone size={15}/>
            Смартфоны
            <span className="screenshots-tab-badge">{nf.format(mobileCount)}</span>
          </button>
          <button
            type="button"
            className={`screenshots-tab ${category==='other'?'active':''}`}
            onClick={()=>setCategory('other')}
          >
            <Sparkles size={15}/>
            Прочие
            <span className="screenshots-tab-badge">{nf.format(counts.other||0)}</span>
          </button>
        </div>

        <div className="screenshots-actions">
          {data.items.length>0&&(
            <button
              type="button"
              className="screenshots-select-all-btn"
              onClick={selectAll}
            >
              {selected.size===data.items.length?'Снять выбор':`Выбрать все (${data.items.length})`}
            </button>
          )}

          {selected.size>0&&(
            <button
              type="button"
              className="screenshots-trash-btn"
              onClick={()=>setTrashConfirm(Array.from(selected))}
            >
              <Trash2 size={16}/>
              В корзину ({selected.size})
            </button>
          )}
        </div>
      </div>

      {loading?(
        <div className="screenshots-empty" role="status">
          <p>Поиск скриншотов по триггерам…</p>
        </div>
      ):data.items.length===0?(
        <div className="screenshots-empty">
          <Crop size={48}/>
          <h2>Скриншотов не обнаружено</h2>
          <p>
            Многофакторный анализатор проверяет шаблоны имён файлов, системные папки скриншотов,
            EXIF-теги программ захвата экрана и типичные разрешения мониторов и дисплеев смартфонов.
          </p>
        </div>
      ):(
        <div className="screenshots-grid">
          {data.items.map(item=>{
            const isSelected=selected.has(item.photo.id);
            const thumbUrl=thumbnails[item.photo.id];
            const catLabel=item.category==='pc_windows'?'ПК':item.category.startsWith('mobile')?'Смартфон':'Экран';

            return (
              <div
                key={item.photo.id}
                className={`screenshot-card ${isSelected?'selected':''}`}
              >
                <div
                  className="screenshot-thumb-box"
                  onClick={()=>onOpenPhoto(item.photo,category)}
                >
                  {thumbUrl?(
                    <img src={thumbUrl} alt={fileName(item.photo.path)} loading="lazy"/>
                  ):(
                    <Image size={32} opacity={0.3}/>
                  )}
                  <span className="screenshot-category-tag">
                    {item.category==='pc_windows'?<Monitor size={12}/>:<Smartphone size={12}/>}
                    {catLabel}
                  </span>
                  <input
                    type="checkbox"
                    className="screenshot-select-checkbox"
                    checked={isSelected}
                    onChange={e=>toggleSelect(item.photo.id,e)}
                    onClick={e=>e.stopPropagation()}
                    aria-label={`Выбрать ${fileName(item.photo.path)}`}
                  />
                </div>

                <div className="screenshot-info">
                  <div className="screenshot-name" title={item.photo.path}>
                    {fileName(item.photo.path)}
                  </div>
                  <div className="screenshot-meta">
                    <span>
                      {item.photo.details?`${item.photo.details.width} × ${item.photo.details.height}`:'Экран'}
                    </span>
                    <span>Уверенность {Math.round(item.score*100)}%</span>
                  </div>
                  {item.triggers_matched.length>0&&(
                    <div className="screenshot-triggers" title={item.triggers_matched.join(', ')}>
                      Триггеры: {item.triggers_matched.map(t=>t.split(':')[0]).join(', ')}
                    </div>
                  )}
                </div>

                <div className="screenshot-card-actions">
                  <button
                    type="button"
                    className="screenshot-action-btn reject"
                    title="Вернуть в общую галерею и понизить скоринг"
                    onClick={()=>handleAction(item.photo.id,'mark_not_screenshot')}
                  >
                    <XCircle size={14}/>
                    Не скриншот
                  </button>

                  <button
                    type="button"
                    className="screenshot-action-btn"
                    title="Переместить файл в корзину Windows"
                    onClick={()=>setTrashConfirm([item.photo.id])}
                  >
                    <Trash2 size={14}/>
                    В корзину
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {trashConfirm&&(
        <Dialog
          title="Перемещение в корзину Windows"
          onClose={()=>setTrashConfirm(null)}
        >
          <div style={{padding:'0.5rem 0 1rem'}}>
            <p>
              Вы действительно хотите переместить{' '}
              <strong>{trashConfirm.length===1?'выбранный скриншот':`${trashConfirm.length} скриншотов`}</strong>{' '}
              в системную корзину Windows?
            </p>
            <p style={{color:'var(--text-muted)',fontSize:'0.85rem',marginTop:'0.5rem'}}>
              Это действие освободит место на диске. Вы сможете восстановить файлы из Корзины при необходимости.
            </p>
          </div>
          <div style={{display:'flex',justifyContent:'flex-end',gap:'0.5rem'}}>
            <button type="button" className="text-button" onClick={()=>setTrashConfirm(null)}>
              Отмена
            </button>
            <button
              type="button"
              className="screenshots-trash-btn"
              onClick={()=>executeTrash(trashConfirm)}
            >
              <Trash2 size={15}/>
              Переместить в корзину ({trashConfirm.length})
            </button>
          </div>
        </Dialog>
      )}
    </div>
  );
}
