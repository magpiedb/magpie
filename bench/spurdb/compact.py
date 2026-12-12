#!/usr/bin/env python3
"""Compaction of a SpurDB Iceberg table with Apache Spark, as SpurDB's README says ("a long-lived Iceberg table needs
periodic compaction by an engine with Iceberg maintenance support, such as Spark"). The SpurDB server is stopped.

  python compact.py <the sqlite catalog> <the warehouse folder> <out.json> [sort]

Spark's own procedure with its defaults: CALL rewrite_data_files (bin-pack to 512 MB files). `sort`: the same call with
strategy 'sort', by trace_id: NOT in SpurDB's docs, our addition, to show what another order of the rows gives.
The catalog of SpurDB is the SQL catalog of iceberg-rust in sqlite, with the name `sql`: Spark's JDBC catalog reads it.
https://iceberg.apache.org/docs/latest/spark-procedures/#rewrite_data_files
"""
import json, os, sys, time
from pyspark.sql import SparkSession

cat, wh, out = sys.argv[1:4]
sort = len(sys.argv) > 4 and sys.argv[4] == "sort"
t0 = time.time()
s = (SparkSession.builder.master("local[16]").appName("compact")
     .config("spark.driver.memory", "40g").config("spark.driver.maxResultSize", "4g").config("spark.local.dir", os.environ.get("W", "/mnt/nvme") + "/tmp")
     .config("spark.jars.packages", "org.apache.iceberg:iceberg-spark-runtime-4.0_2.13:1.10.0,org.xerial:sqlite-jdbc:3.49.1.0")
     .config("spark.sql.extensions", "org.apache.iceberg.spark.extensions.IcebergSparkSessionExtensions")
     .config("spark.sql.catalog.sql", "org.apache.iceberg.spark.SparkCatalog").config("spark.sql.catalog.sql.type", "jdbc")
     .config("spark.sql.catalog.sql.uri", f"jdbc:sqlite:{cat}").config("spark.sql.catalog.sql.jdbc.schema-version", "V1").config("spark.sql.catalog.sql.warehouse", wh)
     .config("spark.ui.enabled", "false").getOrCreate())
s.sparkContext.setLogLevel("WARN")
T = "sql.default_db.traces_table"
size = lambda: s.sql(f"SELECT count(*) AS files, sum(file_size_in_bytes) AS bytes, sum(record_count) AS rows_ FROM {T}.files").collect()[0].asDict()
before = size()
t1 = time.time()
how = "strategy => 'sort', sort_order => 'trace_id ASC, start_time ASC', options => map('rewrite-all','true')" if sort else "options => map('min-input-files','2')"
r = s.sql(f"CALL sql.system.rewrite_data_files(table => 'default_db.traces_table', {how})").collect()[0].asDict()
t2 = time.time()
after = size()
json.dump({"step": "compact", "strategy": "sort by trace_id (our addition)" if sort else "bin-pack (the default)", "call": how, "spark": s.version, "before": before, "after": after, "result": {k: v for k, v in r.items()},
           "seconds_of_the_call": round(t2 - t1, 1), "seconds_with_the_start_of_spark": round(t2 - t0, 1), "cpus": "16 (the whole machine; the server is stopped)"}, open(out, "w"), indent=1, default=str)
print(before, after, round(t2 - t1, 1), "s")
