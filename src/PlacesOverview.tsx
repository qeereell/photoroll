import {useEffect,useRef} from 'react';
import {DomUtil,geoJSON,latLng} from 'leaflet';
import type {Map as LeafletMap} from 'leaflet';
import type {FeatureCollection} from 'geojson';
import type {MapMarker} from './places-api';
import {PlacesPanRenderer} from './places-pan-renderer';
import {attachPlaceDetail} from './places-detail';
import type {StreetLabel} from './places-detail';
import landUrl from './assets/places-land.json?url';
import worldOutline from './assets/natural-earth-110m.json';
import overviewUrl from './assets/places-overview.json?url';

type LabelKind='city'|'lake'|'river'|'sea'|'street';
type Label=[LabelKind,number,number,number,number,string];
type Box={left:number;top:number;right:number;bottom:number};
type Overview={labels:Label[];rivers:FeatureCollection;lakes:FeatureCollection};
const world=worldOutline as FeatureCollection;
const initialLand:FeatureCollection={
  type:'FeatureCollection',
  features:world.features.filter(feature=>feature.geometry.type.includes('Polygon')),
};
const borders:FeatureCollection={
  type:'FeatureCollection',
  features:world.features.filter(feature=>feature.geometry.type.includes('Line')),
};
const copies=[-360,0,360];

function localMapData<T>(url:string,signal:AbortSignal):Promise<T>{
  return fetch(url,{signal}).then(response=>{
    if(!response.ok)throw new Error(`Map asset: ${response.status}`);
    return response.json();
  });
}

function box(left:number,top:number,width:number,height:number):Box{
  return {left,top,right:left+width,bottom:top+height};
}

function overlaps(a:Box,b:Box){
  return a.left<b.right&&a.right>b.left&&a.top<b.bottom&&a.bottom>b.top;
}

function labelPositions(city:boolean,x:number,y:number,width:number,height:number){
  if(city)return [
    box(x+7,y-height/2,width,height),
    box(x-width-7,y-height/2,width,height),
    box(x-width/2,y+11,width,height),
    box(x-width/2,y-height-7,width,height),
    box(x+34,y-height/2,width,height),
    box(x-width-34,y-height/2,width,height),
    box(x-width/2,y-height-53,width,height),
  ];
  return [
    box(x-width/2,y-height/2,width,height),
    box(x-width/2,y-height-7,width,height),
    box(x-width/2,y+7,width,height),
    box(x-width/2,y+28,width,height),
    box(x-width/2,y-height-34,width,height),
    box(x+34,y-height/2,width,height),
    box(x-width-34,y-height/2,width,height),
  ];
}

function drawLabels(leaflet:LeafletMap,layer:HTMLElement,markers:MapMarker[],measure:CanvasRenderingContext2D,labels:Label[],streets:Label[]){
  const {x:width,y:height}=leaflet.getSize();
  const center=leaflet.getCenter().lng;
  const zoom=leaflet.getZoom();
  const occupied=[box(width-60,0,60,131),box(width-216,height-26,216,26)];
  const project=(lat:number,lng:number)=>leaflet.latLngToContainerPoint([lat,lng+360*Math.round((center-lng)/360)]);
  for(const marker of markers){
    const position=project(marker.latitude,marker.longitude);
    occupied.push(box(position.x-29,position.y-52,61,60));
  }

  const fragment=document.createDocumentFragment();
  const visible=new Set<string>();
  const labelLimit=Math.min(180,Math.max(14,Math.floor(width*height/3900)));
  const family=getComputedStyle(leaflet.getContainer()).fontFamily;
  const bounds=leaflet.getBounds();
  for(const [kind,minZoom,priority,lng,lat,title] of (zoom>=13&&streets.length?[...labels,...streets]:labels)){
    if(visible.size>=labelLimit)break;
    if(minZoom>zoom||lat<bounds.getSouth()||lat>bounds.getNorth())continue;
    const key=`${kind}:${title}`;
    if(visible.has(key))continue;
    const {x,y}=project(lat,lng);
    if(x<8||x>width-8||y<8||y>height-8)continue;
    const city=kind==='city', major=city&&priority<39;
    measure.font=city?`${major?700:600} ${major?13:12}px ${family}`
      :kind==='street'?`600 11px ${family}`:`italic 600 12px ${family}`;
    const labelWidth=Math.ceil(measure.measureText(title).width)+8;
    const place=labelPositions(city,x,y,labelWidth,20).find(candidate=>
      candidate.left>=4&&candidate.right<=width-4&&candidate.top>=3&&candidate.bottom<=height-3&&
      !occupied.some(other=>overlaps(candidate,other)),
    );
    if(!place)continue;
    occupied.push(place);
    visible.add(key);

    const text=document.createElement('span');
    text.className=`places-label places-label--${kind}${major?' places-label--major':''}`;
    text.textContent=title;
    text.style.left=`${place.left}px`;
    text.style.top=`${place.top}px`;
    fragment.append(text);
    if(city){
      const dot=document.createElement('i');
      dot.className=major?'places-city-dot places-city-dot--major':'places-city-dot';
      dot.style.left=`${x}px`;
      dot.style.top=`${y}px`;
      fragment.append(dot);
      occupied.push(box(x-4,y-4,8,8));
    }
  }
  DomUtil.setPosition(layer,leaflet.containerPointToLayerPoint([0,0]));
  layer.replaceChildren(fragment);
}

export default function PlacesOverview({leaflet,markers,onPetersburgDetail}:{
  leaflet:LeafletMap;markers:MapMarker[];onPetersburgDetail:(visible:boolean)=>void;
}){
  const markerState=useRef(markers);
  const redraw=useRef<()=>void>(()=>{});

  useEffect(()=>{
    // SVG presentation attributes use theme variables and update with the rest of the map.
    const renderer=new PlacesPanRenderer(leaflet);
    const options=copies.map(offset=>({
        interactive:false,
        renderer,
        coordsToLatLng:([lng,lat]:number[])=>latLng(Math.max(-85.05112878,Math.min(85.05112878,lat)),lng+offset),
    }));
    const drawLand=(source:FeatureCollection)=>options.map(copy=>
        geoJSON(source,{...copy,style:()=>({
          color:'var(--places-line)',weight:.65,
          opacity:1,fillColor:'var(--places-land)',fillOpacity:1,
        })}).addTo(leaflet).bringToBack());
    let landLayers=drawLand(initialLand);
    const borderLayers=options.map(copy=>geoJSON(borders,{...copy,style:()=>({
      color:'var(--places-line)',weight:1,fill:false,
    })}).addTo(leaflet));
    const waterLayers:ReturnType<typeof geoJSON>[]=[];
    const controller=new AbortController();

    const pane=leaflet.getPane('places-overview-labels')!;
    const node=DomUtil.create('div','places-overview-labels',pane);
    node.setAttribute('aria-hidden','true');
    const measure=document.createElement('canvas').getContext('2d');
    let labels:Label[]=[];
    let streetLabels:Label[]=[];
    let drawnAt=leaflet.containerPointToLayerPoint([0,0]);
    const update=()=>{
      drawnAt=leaflet.containerPointToLayerPoint([0,0]);
      if(measure)drawLabels(leaflet,node,markerState.current,measure,labels,streetLabels);
    };
    const pan=()=>{
      if(node.style.visibility!=='hidden'&&drawnAt.distanceTo(leaflet.containerPointToLayerPoint([0,0]))>=120)update();
    };
    const detail=(visible:boolean,names:StreetLabel[])=>{
      streetLabels=names.map(([lng,lat,name])=>['street',13,170,lng,lat,name]);
      onPetersburgDetail(visible);
      update();
    };
    const hide=()=>{node.style.visibility='hidden';};
    const show=()=>{update();node.style.visibility='';};
    let active=true;
    redraw.current=update;
    leaflet.on('zoomstart',hide);
    leaflet.on('move',pan);
    leaflet.on('moveend resize',show);
    const stopDetail=attachPlaceDetail(leaflet,detail);
    show();
    void localMapData<FeatureCollection>(landUrl,controller.signal).then(source=>{
      if(!active)return;
      const detailedLand=drawLand(source);
      for(const layer of landLayers)layer.remove();
      landLayers=detailedLand;
    }).catch(()=>{});
    void localMapData<Overview>(overviewUrl,controller.signal).then(overview=>{
      if(!active)return;
      for(const copy of options){
        waterLayers.push(geoJSON(overview.rivers,{...copy,style:feature=>({
          className:feature?.properties?.rank<=3?'places-river places-river--major':'places-river',
          color:'var(--places-river)',weight:feature?.properties?.rank<=3?1.12:.72,fill:false,
        })}).addTo(leaflet));
        waterLayers.push(geoJSON(overview.lakes,{...copy,style:()=>({
          className:'places-lake',color:'var(--places-river)',weight:.55,
          fillColor:'var(--places-water)',opacity:.78,fillOpacity:1,
        })}).addTo(leaflet));
      }
      labels=overview.labels;
      update();
    }).catch(()=>{});
    void document.fonts.ready.then(()=>{if(active)update();});
    return ()=>{
      active=false;
      controller.abort();
      redraw.current=()=>{};
      leaflet.off('zoomstart',hide);
      leaflet.off('move',pan);
      leaflet.off('moveend resize',show);
      stopDetail();
      node.remove();
      for(const layer of [...landLayers,...borderLayers,...waterLayers])layer.remove();
      renderer.remove();
    };
  },[leaflet,onPetersburgDetail]);

  useEffect(()=>{
    markerState.current=markers;
    redraw.current();
  },[markers]);
  return null;
}
