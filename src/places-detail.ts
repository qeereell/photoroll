import {geoJSON,latLng,latLngBounds} from 'leaflet';
import type {GeoJSON,LatLngBounds,Map as LeafletMap,PathOptions} from 'leaflet';
import type {Feature,FeatureCollection} from 'geojson';
import {PlacesPanRenderer} from './places-pan-renderer';
import regionalUrl from './assets/places-regional.json?url';
import petersburgUrl from './assets/places-petersburg.json?url';

export type StreetLabel=[number,number,string];
type DetailData={features:FeatureCollection;labels?:StreetLabel[]};
const petersburgBounds=latLngBounds([59.65,29.3],[60.25,31.25]);
const copies=[-360,0,360];

function isInRegion(view:LatLngBounds){
  return copies.some(offset=>view.intersects(latLngBounds(
    [petersburgBounds.getSouth(),petersburgBounds.getWest()+offset],
    [petersburgBounds.getNorth(),petersburgBounds.getEast()+offset],
  )));
}

function intersects(feature:Feature,bounds:LatLngBounds,offset:number){
  if(!feature.bbox)return false;
  const [west,south,east,north]=feature.bbox;
  const margin=.001; // The stored bounding boxes were rounded for distribution.
  return north+margin>=bounds.getSouth()&&south-margin<=bounds.getNorth()&&
    east+offset+margin>=bounds.getWest()&&west+offset-margin<=bounds.getEast();
}

function style(feature?:Feature):PathOptions{
  const properties=feature?.properties;
  const layer=properties?.layer;
  const level=properties?.level;
  if(layer==='urban'||layer==='park'||layer==='water'){
    const fill=layer==='water'?'var(--places-water)':`var(--places-${layer})`;
    return {className:`places-detail-${layer}`,stroke:layer==='water',weight:.55,
      color:'var(--places-river)',fillColor:fill,fillOpacity:layer==='urban'?.56:1};
  }
  if(layer==='stream'||layer==='rail')return {
    className:`places-detail-${layer}`,fill:false,
    color:layer==='stream'?'var(--places-river)':'var(--places-rail)',
    weight:layer==='stream'?1.1:.85,dashArray:layer==='rail'?'3 3':undefined,
  };
  const major=properties?.major||level<=1;
  const weight=level==null?(major?1.12:.85):[2.8,2.1,1.48,1.05,.64][level];
  return {className:major?'places-detail-road places-detail-road--major':'places-detail-road',
    color:major?'var(--places-major-road)':'var(--places-road)',weight,opacity:major?1:.86,fill:false};
}

function drawOrder(feature:Feature){
  const {layer,level}=feature.properties??{};
  if(layer==='urban'||layer==='park')return 0;
  if(layer==='water')return 1;
  if(layer==='stream')return 2;
  if(layer==='rail')return 3;
  return level==null?4:9-level;
}

function visibleAt(feature:Feature,zoom:number){
  const {layer,level}=feature.properties??{};
  if(layer==='road'&&level!=null)return zoom>=(level===4?12:level===3?10:9);
  return true;
}

function localSource(
  map:LeafletMap,url:string,pane:string,minZoom:number,
  qualifies:(view:LatLngBounds)=>boolean,changed:(active:boolean,labels:StreetLabel[])=>void,
){
  const renderer=new PlacesPanRenderer(map,pane);
  const controller=new AbortController();
  let pending=false;
  let source:DetailData|null=null;
  let drawn:GeoJSON[]=[];
  let currentZoom=0;
  let coverage:LatLngBounds|null=null;
  let visible=false;
  const display=(active:boolean)=>{
    if(active===visible)return;
    visible=active;
    changed(active,active?source?.labels??[]:[]);
  };
  function clear(){
    for(const layer of drawn)layer.remove();
    drawn=[];
    coverage=null;
  }
  function refresh(){
    const view=map.getBounds();
    const zoom=map.getZoom();
    if(zoom<minZoom||!qualifies(view)){
      if(drawn.length)clear();
      display(false);
      return;
    }
    if(!source){
      if(!pending){
        pending=true;
        void fetch(url,{signal:controller.signal}).then(response=>{
          if(!response.ok)throw new Error(`Map asset: ${response.status}`);
          return response.json();
        }).then((data:DetailData|FeatureCollection)=>{
          if(controller.signal.aborted)return;
          source='type' in data?{features:data}:data;
          source.features.features.sort((a,b)=>drawOrder(a)-drawOrder(b));
          refresh();
        }).catch(error=>{
          if(!controller.signal.aborted)console.warn('Photo Roll local map:',error);
        });
      }
      return;
    }
    if(coverage?.contains(view)&&currentZoom===zoom)return;
    clear();
    currentZoom=zoom;
    coverage=view.pad(.65);
    for(const offset of copies){
      const features=source.features.features.filter(feature=>visibleAt(feature,zoom)&&intersects(feature,coverage!,offset));
      if(features.length){
        const subset:FeatureCollection={type:'FeatureCollection',features};
        const options={
          interactive:false,renderer,style,
          coordsToLatLng:([lng,lat]:number[])=>latLng(lat,lng+offset),
        };
        drawn.push(geoJSON(subset,options).addTo(map));
      }
    }
    display(drawn.length>0);
  }
  map.on('move moveend',refresh);
  refresh();
  return ()=>{
    controller.abort();
    map.off('move moveend',refresh);
    clear();
    renderer.remove();
  };
}

export function attachPlaceDetail(map:LeafletMap,onPetersburg:(active:boolean,labels:StreetLabel[])=>void){
  const stopRegional=localSource(map,regionalUrl,'places-regional',6,()=>true,()=>{});
  const stopPetersburg=localSource(map,petersburgUrl,'places-petersburg',9,isInRegion,onPetersburg);
  return ()=>{stopPetersburg();stopRegional();};
}
