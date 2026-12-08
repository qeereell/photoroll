"""Build generalised global geometry from Natural Earth v5.1.2."""
import argparse
from collections import defaultdict
import json
from pathlib import Path

from shapely.geometry import LineString, MultiLineString, Polygon, mapping, shape
from shapely.ops import clip_by_rect

from prepare_places_overview import collection, compact, features


def geometry_feature(geometry, tolerance, **properties):
    outline = shape(geometry).simplify(tolerance, preserve_topology=True)
    if outline.is_empty:
        return None
    result = mapping(outline)
    return {
        "type": "Feature",
        "bbox": [round(value, 3) for value in outline.bounds],
        "properties": properties,
        "geometry": {"type": result["type"], "coordinates": compact(result["coordinates"])},
    }


def build(source, output):
    land = []
    for _, geometry in features(source, "ne_10m_land"):
        outline = geometry_feature(geometry, .012)
        if outline:
            outline.pop("bbox")
            land.append(outline)

    detail = []
    for props, geometry in features(source, "ne_10m_urban_areas"):
        if props["min_zoom"] <= 8 and props["area_sqkm"] >= 20:
            polygon = geometry_feature(geometry, .006, layer="urban")
            if polygon:
                detail.append(polygon)
    for props, geometry in features(source, "ne_10m_roads"):
        if (props.get("min_zoom") or 99) <= 7 and props.get("scalerank", 9) <= 5 and not props.get("ignore"):
            road = geometry_feature(geometry, .009, layer="road",
                                    major=bool(props.get("expressway")) or props.get("scalerank", 9) <= 4)
            if road:
                detail.append(road)

    for name, items in (("places-land", land), ("places-regional", detail)):
        target = output / f"{name}.json"
        target.write_text(json.dumps(collection(items), separators=(",", ":")) + "\n", encoding="utf-8")
        print(f"{target.name}: {len(items)} features, {target.stat().st_size} bytes")


ROAD_LEVEL = {
    "motorway": 0, "trunk": 0, "primary": 1, "secondary": 2, "tertiary": 3,
    "unclassified": 4, "residential": 4, "living_street": 4, "pedestrian": 4,
}
PETERSBURG_BOUNDS = (29.3, 59.65, 31.25, 60.25)


def build_petersburg(source, output):
    shapes = defaultdict(list)
    areas = []
    names = {}
    seen = set()
    for filename in ("stpetersburg-transport.json", "stpetersburg-local.json"):
        payload = json.loads((source / filename).read_bytes())
        if payload.get("remark") or not payload.get("elements"):
            raise ValueError(f"Incomplete OpenStreetMap response: {filename}")
        for item in payload["elements"]:
            if item["type"] != "way" or item["id"] in seen:
                continue
            seen.add(item["id"])
            coords = [(p["lon"], p["lat"]) for p in item.get("geometry", [])]
            if len(coords) < 2:
                continue
            tags = item.get("tags", {})
            road = ROAD_LEVEL.get(tags.get("highway"))
            if road is not None:
                layer = "road"
            elif tags.get("railway") == "rail":
                layer, road = "rail", 0
            elif tags.get("waterway") in ("river", "canal"):
                layer, road = "stream", 0
            elif len(coords) >= 4 and coords[0] == coords[-1]:
                layer = "water" if tags.get("natural") == "water" else "park"
                polygon = clip_by_rect(Polygon(coords).buffer(0), *PETERSBURG_BOUNDS)
                if not polygon.is_empty and polygon.area >= .000015:
                    feature = geometry_feature(mapping(polygon), .00025, layer=layer)
                    if feature:
                        areas.append(feature)
                continue
            else:
                continue

            segment = clip_by_rect(LineString(coords), *PETERSBURG_BOUNDS).simplify(.00015)
            lines = list(segment.geoms) if segment.geom_type == "MultiLineString" else [segment]
            for line in lines:
                if line.is_empty or line.geom_type != "LineString":
                    continue
                middle = line.interpolate(.5, normalized=True)
                x, y = middle.x, middle.y
                shapes[(layer, road, int(x * 7), int(y * 10))].append(line)
                title = tags.get("name:ru") or tags.get("name")
                if layer == "road" and road <= 3 and title and line.length >= .006:
                    if title not in names or names[title][0] < line.length:
                        names[title] = (line.length, x, y)

    items = areas
    for (layer, level, _, _), lines in shapes.items():
        feature = geometry_feature(mapping(MultiLineString(lines)), .00015, layer=layer, level=level)
        if feature:
            items.append(feature)
    labels = [[round(lon, 4), round(lat, 4), title]
              for title, (_, lon, lat) in sorted(names.items(), key=lambda entry: -entry[1][0])]
    result = {"features": collection(items), "labels": labels}
    target = output / "places-petersburg.json"
    target.write_text(json.dumps(result, ensure_ascii=False, separators=(",", ":")) + "\n", encoding="utf-8")
    print(f"{target.name}: {len(items)} features, {len(labels)} names, {target.stat().st_size} bytes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.source, args.output)
    build_petersburg(args.source, args.output)
