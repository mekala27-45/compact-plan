"""Run a round trip on scratch files with pyarrow==26.0.1 and numpy==2.4.3."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile

import pyarrow as pa
import pyarrow.parquet as pq


def main(binary):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        manifest = []
        expected = {}
        for day in ("01", "02", "03"):
            folder = root / f"day={day}"
            folder.mkdir()
            expected[day] = []
            for part in range(8):
                path = folder / f"part-{part}.parquet"
                values = [int(day) * 10000 + part * 100 + n for n in range(100)]
                expected[day].extend(values)
                pq.write_table(pa.table({"event_id": values}), path, compression="snappy")
                manifest.append(dict(path=path.relative_to(root).as_posix(),
                                     size_bytes=path.stat().st_size, partition={"day": day}))

        data = "\n".join(map(json.dumps, manifest)).encode()
        result = json.loads(subprocess.check_output([binary, "-"], input=data))
        assert len(result["selected"]) == result["summary"]["files_after"] == 3
        assert result["summary"]["read_bytes"] == sum(r["size_bytes"] for r in manifest)
        actual = {}
        written = 0
        for group in result["selected"]:
            day = group["partition"]["day"]
            tables = [pq.ParquetFile(root / f["path"]).read() for f in group["files"]]
            sink = pa.BufferOutputStream()
            pq.write_table(pa.concat_tables(tables), sink, compression="snappy")
            output = sink.getvalue()
            written += output.size
            actual[day] = sorted(pq.read_table(pa.BufferReader(output))["event_id"].to_pylist())
        assert actual == expected
        print(f"PARQUET 24 inputs, 3 in-memory outputs, 2400 rows preserved, "
              f"estimated_write={result['summary']['estimated_write_bytes']}, actual_write={written}")


if __name__ == "__main__":
    main(sys.argv[1])
