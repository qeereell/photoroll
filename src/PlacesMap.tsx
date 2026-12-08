import {useEffect,useRef,useState} from 'react';
import {createPortal} from 'react-dom';
import {divIcon,DomEvent,latLngBounds,map,marker,point,rectangle} from 'leaflet';
import type {Map as LeafletMap} from 'leaflet';
import {MapPin} from 'lucide-react';
import {assetUrl} from './api';
import {useThumbnail} from './useThumbnail';
import type {MapBounds,MapMarker,MapView} from './places-api';
import {visibleTiles} from './places-tiles';
import {offlineLayer} from './places-offline-layer';
import type {OfflineRegion} from './offline-maps-api';
import {OFFLINE_MIN_ZOOM,tileCoverage} from './offline-maps-api';
import PlacesOverview from './PlacesOverview';
import 'leaflet/dist/leaflet.css';

const WEB_MERCATOR_LIMIT=85.0511287798;
const clampLat=(lat:number)=>Math.max(-WEB_MERCATOR_LIMIT,Math.min(WEB_MERCATOR_LIMIT,lat));
export const normalLongitude=(lng:number)=>((lng+180)%360+360)%360-180;
const nearLongitude=(lng:number,center:number)=>center+normalLongitude(lng-center);

export type MapControls={
  zoom:(step:number)=>void;
  fit:(bounds:MapBounds,maxZoom?:number,minZoom?:number)=>void;
  center:(lat:number,lng:number,zoom:number)=>void;
  stopTiles:()=>Promise<void>;
};

function frame(leaflet:LeafletMap):MapView{
  const bounds=leaflet.getBounds();
  const size=leaflet.getSize();
  const span=bounds.getEast()-bounds.getWest();
  const west=normalLongitude(span>=360?leaflet.getCenter().lng-180:bounds.getWest());
  return {
    bounds:{
      west,east:west+Math.min(360,span),
      south:bounds.getSouth()<=-WEB_MERCATOR_LIMIT?-90:bounds.getSouth(),
      north:bounds.getNorth()>=WEB_MERCATOR_LIMIT?90:bounds.getNorth(),
    },
    columns:Math.max(1,Math.floor(size.x/82)),
    rows:Math.max(1,Math.floor(size.y/72)),
    zoom:leaflet.getZoom(),
  };
}

function ThumbnailMarker({item,onSelect}:{item:MapMarker;onSelect:()=>void}){
  const {result}=useThumbnail({id:item.id,content_revision:item.revision});
  return <button type="button" className="places-pin" onClick={onSelect}
    aria-label={item.count>1?`Группа · ${item.count} фото`:'Открыть фотографию на карте'}>
    {result?<img src={assetUrl(result.path)} alt="" draggable={false}/>:<MapPin size={22} aria-hidden="true"/>}
    {item.count>1&&<span>{item.count.toLocaleString('ru-RU')}</span>}
  </button>;
}

function MarkerPortal({leaflet,item,onSelect}:{leaflet:LeafletMap;item:MapMarker;onSelect:()=>void}){
  const [node]=useState(()=>document.createElement('div'));
  useEffect(()=>{
    const point=[clampLat(item.latitude),nearLongitude(item.longitude,leaflet.getCenter().lng)] as [number,number];
    DomEvent.disableClickPropagation(node);
    const layer=marker(point,{
      keyboard:false,
      icon:divIcon({className:'places-pin-anchor',html:node,iconSize:[48,48],iconAnchor:[24,45]}),
    }).addTo(leaflet);
    return ()=>{layer.remove();};
  },[leaflet,item,node]);
  return createPortal(<ThumbnailMarker item={item} onSelect={onSelect}/>,node);
}

export default function PlacesMap({online,markers,ready,onView,onMove,onMarker,onFailure,onPetersburgDetail,regions,selection}:{
  online:boolean;markers:MapMarker[];ready:(controls:MapControls)=>void;
  onView:(view:MapView)=>void;onMove:()=>void;onMarker:(marker:MapMarker)=>void;onFailure:(failed:boolean)=>void;
  onPetersburgDetail:(visible:boolean)=>void;
  regions:OfflineRegion[];selection:MapBounds|null;
}){
  const container=useRef<HTMLDivElement>(null);
  const [leaflet,setLeaflet]=useState<LeafletMap|null>(null);
  const tiles=useRef<ReturnType<typeof visibleTiles>|null>(null);
  const handlers=useRef({online,ready,onView,onMove,onFailure,regions});
  handlers.current={online,ready,onView,onMove,onFailure,regions};

  useEffect(()=>{
    const instance=map(container.current!,{
      zoomControl:false,attributionControl:false,minZoom:1,maxZoom:19,
      worldCopyJump:true,zoomAnimation:false,fadeAnimation:false,inertia:false,
      maxBounds:latLngBounds([-WEB_MERCATOR_LIMIT,-540],[WEB_MERCATOR_LIMIT,540]),
      maxBoundsViscosity:1,keyboard:true,
    }).setView([22,0],2);
    instance.createPane('places-regional').style.zIndex='410';
    instance.createPane('places-petersburg').style.zIndex='420';
    instance.createPane('places-overview-labels').style.zIndex='430';
    instance.createPane('places-raster').style.zIndex='435';
    const pane=instance.createPane('places-offline');
    pane.style.zIndex='450';
    pane.style.pointerEvents='none';
    instance.createPane('places-offline-selection').style.zIndex='460';
    const raster=visibleTiles(instance,failed=>handlers.current.onFailure(failed),(z,x,y)=>
      z>=OFFLINE_MIN_ZOOM&&handlers.current.regions.some(region=>tileCoverage(region,z,x,y)
        .some(rect=>rect.width===1&&rect.height===1)));
    tiles.current=raster;
    const start=()=>{raster.pause();handlers.current.onMove();};
    const end=()=>{
      handlers.current.onView(frame(instance));
      raster.update(handlers.current.online);
    };
    instance.on('movestart zoomstart',start);
    instance.on('moveend',end);
    const observer=new ResizeObserver(()=>instance.invalidateSize({pan:false,debounceMoveend:true}));
    observer.observe(container.current!);
    setLeaflet(instance);
    handlers.current.ready({
      zoom:step=>instance.setZoom(instance.getZoom()+step,{animate:false}),
      fit:(bounds,maxZoom=14,minZoom)=>{
        const area=latLngBounds([clampLat(bounds.south),bounds.west],[clampLat(bounds.north),bounds.east]);
        const padding=point(58,58);
        if(minZoom!==undefined&&instance.getBoundsZoom(area,false,padding.multiplyBy(2))<minZoom){
          instance.setView(area.getCenter(),minZoom,{animate:false});
          return;
        }
        instance.fitBounds(area,{padding,maxZoom,animate:false});
      },
      center:(lat,lng,zoom)=>instance.setView([clampLat(lat),nearLongitude(lng,instance.getCenter().lng)],zoom,{animate:false}),
      stopTiles:raster.stop,
    });
    end();
    return ()=>{
      observer.disconnect();
      void raster.stop();
      instance.off();
      instance.remove();
      tiles.current=null;
      setLeaflet(null);
    };
  },[]);

  useEffect(()=>{tiles.current?.update(online);},[online,regions]);
  useEffect(()=>{
    if(leaflet&&regions.length)return offlineLayer(leaflet,regions);
  },[leaflet,regions]);
  useEffect(()=>{
    if(!leaflet||!selection)return;
    const {north,south,west,east}=selection;
    const border=rectangle([[clampLat(south),west],[clampLat(north),east]],{
      className:'places-offline-outline',weight:2,fillOpacity:.08,interactive:false,
      dashArray:'6 4',pane:'places-offline-selection',smoothFactor:0,
    }).addTo(leaflet);
    const place=()=>{
      const middle=(west+east)/2;
      const shifted=nearLongitude(middle,leaflet.getCenter().lng)-middle;
      border.setBounds([[clampLat(south),west+shifted],[clampLat(north),east+shifted]]);
    };
    place();
    leaflet.on('moveend',place);
    return ()=>{leaflet.off('moveend',place);border.remove();};
  },[leaflet,selection]);
  return <>
    <div ref={container} className="places-map" role="region" aria-label="Карта фотографий"/>
    {leaflet&&<><PlacesOverview leaflet={leaflet} markers={markers} onPetersburgDetail={onPetersburgDetail}/>{markers.map(item=><MarkerPortal key={item.id} leaflet={leaflet}
      item={item} onSelect={()=>onMarker(item)}/>)}</>}
  </>;
}
