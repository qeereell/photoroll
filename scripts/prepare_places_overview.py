"""Compact Natural Earth v5.1.2 GeoJSON for Photo Roll's local overview."""
import argparse
import json
import math
from pathlib import Path


RIVER_NAMES = {
    "Neva": "Нева", "Volga": "Волга", "Don": "Дон", "Dnepr": "Днепр",
    "Dnieper": "Днепр", "Oka": "Ока", "Kama": "Кама", "Svir": "Свирь",
    "Luga": "Луга", "Narva": "Нарва", "Vuoksi": "Вуокса", "Volkhov": "Волхов",
    "Seine": "Сена", "Danube": "Дунай", "Rhine": "Рейн", "Elbe": "Эльба",
}


def compact(value):
    if isinstance(value, (list, tuple)):
        return [compact(item) for item in value]
    return round(value, 3) if isinstance(value, float) else value


def features(source, layer):
    payload = json.loads((source / f"{layer}.geojson").read_bytes())
    for feature in payload["features"]:
        geometry = feature["geometry"]
        if geometry and geometry.get("coordinates"):
            yield {key.lower(): value for key, value in feature["properties"].items()}, geometry


def name(props):
    return props.get("name_ru") or props.get("name_en") or props.get("name")


def collection(items):
    return {"type": "FeatureCollection", "features": items}


def simplify(line, tolerance=0.009):
    """Keep the geometry at overview resolution before rounding coordinates."""
    keep = {0, len(line) - 1}
    pending = [(0, len(line) - 1)]
    while pending:
        start, end = pending.pop()
        farthest, largest = None, tolerance ** 2
        x, y = line[start][:2]
        dx, dy = line[end][0] - x, line[end][1] - y
        length = dx * dx + dy * dy
        for i in range(start + 1, end):
            px, py = line[i][0] - x, line[i][1] - y
            t = min(1, max(0, (px * dx + py * dy) / length)) if length else 0
            distance = (px - t * dx) ** 2 + (py - t * dy) ** 2
            if distance > largest:
                farthest, largest = i, distance
        if farthest is not None:
            keep.add(farthest)
            pending.extend(((start, farthest), (farthest, end)))
    reduced = [line[i] for i in sorted(keep)]
    return line if line[0] == line[-1] and len(reduced) < 4 else reduced


def water_feature(geometry, rank):
    kind, coordinates = geometry["type"], geometry["coordinates"]
    if kind == "LineString":
        coordinates = simplify(coordinates)
    if kind in ("MultiLineString", "Polygon"):
        coordinates = [simplify(line) for line in coordinates if line]
    if kind == "MultiPolygon":
        coordinates = [[simplify(line) for line in polygon if line] for polygon in coordinates]
    return {"type": "Feature", "properties": {"rank": rank},
            "geometry": {"type": kind, "coordinates": compact(coordinates)}}


def polygon_center(geometry):
    rings = geometry["coordinates"]
    if geometry["type"] == "MultiPolygon":
        rings = max(rings, key=lambda polygon: len(polygon[0]))
    ring = rings[0]
    longitude = ring[0][0]
    xs = [longitude + ((pt[0] - longitude + 180) % 360 - 180) for pt in ring]
    ys = [pt[1] for pt in ring]
    return (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2


def line_center(geometry):
    line = geometry["coordinates"]
    if geometry["type"] == "MultiLineString":
        line = max(line, key=len)
    segments = [(a, b, math.hypot((b[0] - a[0]) * math.cos(math.radians(a[1])), b[1] - a[1]))
                for a, b in zip(line, line[1:])]
    distance = sum(length for _, _, length in segments) / 2
    for a, b, length in segments:
        if length > distance:
            ratio = distance / length
            return a[0] + (b[0] - a[0]) * ratio, a[1] + (b[1] - a[1]) * ratio
        distance -= length
    return line[len(line) // 2][:2]


def build(source):
    labels = []
    rivers, lakes = [], []

    def label(kind, zoom, priority, coordinates, title):
        if title:
            lon, lat = coordinates[:2]
            labels.append([kind, zoom, priority, round((lon + 180) % 360 - 180, 3), round(lat, 3), title])

    for props, geometry in features(source, "ne_10m_populated_places"):
        rank = props["scalerank"]
        population = props.get("pop_max") or 0
        capital = props["featurecla"].startswith("Admin-0")
        # Larger cities and national capitals belong to the initial overview.
        if rank <= 2 or population >= 1_000_000:
            zoom = 2 if population >= 3_000_000 or capital else 3
        elif capital or rank <= 4 or population >= 500_000:
            zoom = 4
        elif rank <= 6 or population >= 120_000:
            zoom = 5
        elif rank <= 8 or population >= 30_000:
            zoom = 6
        else:
            zoom = 8
        priority = zoom * 10 + rank - (3 if capital else 0)
        label("city", zoom, priority, geometry["coordinates"], name(props))

    for props, geometry in features(source, "ne_50m_lakes"):
        rank = props["scalerank"]
        lakes.append(water_feature(geometry, rank))
        minimum = 4 if rank <= 1 else 7
        label("lake", minimum, minimum * 10 - 4 + rank, polygon_center(geometry), name(props))

    for props, geometry in features(source, "ne_50m_rivers_lake_centerlines"):
        if props["featurecla"] == "Lake Centerline":
            continue
        rank = props["scalerank"]
        rivers.append(water_feature(geometry, rank))
        zoom = 4 if rank <= 2 else 5 if rank == 3 else 6
        key = name(props)
        if key in ("Neva", "Narva"):
            zoom = 5
        translated = RIVER_NAMES.get(key.rstrip("’'"), key) if key else None
        label("river", zoom, zoom * 10 + 3 + rank, line_center(geometry), translated)

    for props, geometry in features(source, "ne_10m_geography_marine_polys"):
        rank = props["scalerank"]
        if rank > 6:
            continue
        zoom = max(2, rank)
        label("sea", zoom, zoom * 10 - 3 + rank, polygon_center(geometry), name(props))

    labels.sort(key=lambda entry: (entry[2], entry[5], entry[3], entry[4]))
    return {"lakes": collection(lakes), "rivers": collection(rivers), "labels": labels}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="directory with the Natural Earth GeoJSON layers")
    parser.add_argument("output", type=Path, help="destination .json file")
    args = parser.parse_args()
    data = build(args.source)
    args.output.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n", encoding="utf-8")
