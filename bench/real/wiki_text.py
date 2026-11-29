# Text of Wikipedia articles, one article per line, for the index size check of tests/languages.rs (ANU-58).
#
# From the repo root (the files are not gated; license of the data set card: cc-by-sa-3.0, gfdl):
#   R=https://huggingface.co/datasets/wikimedia/wikipedia/resolve/b04c8d1ceb2f5cd4588862100d08de323dccfbaa
#   curl -fL -o th.parquet $R/20231101.th/train-00002-of-00003.parquet   # 87 MB, sha256 ab3e7511b888f3829331546fdec2f399d47f1538ce72462bc945328857a3e685
#   curl -fL -o ko.parquet $R/20231101.ko/train-00002-of-00003.parquet   # 177 MB, sha256 5e16f59e25871042fcd2bb1ca8540085e02a4a88177df95447aefe9420e2be64
#   uv run --with pyarrow python -I bench/real/wiki_text.py th.parquet 20000 th-20000.txt
#   LANG_TEXT=$PWD/th-20000.txt cargo test --release -p magpiedb --test languages size_on_text -- --ignored --nocapture
#   TOKENS_TEXT=$PWD/th-20000.txt cargo test --release -p magpiedb --lib count_tokens -- --ignored --nocapture
# Results of 2026-11-30: results/languages-thwiki-*.json, results/languages-kowiki-*.json.
#
# usage: wiki_text.py <file.parquet> <first N articles> <out.txt>
# One article per line (line breaks inside an article become spaces). Prints counts.
import sys, pyarrow.parquet as pq
src, n, out = sys.argv[1], int(sys.argv[2]), sys.argv[3]
f = pq.ParquetFile(src)
done = bytes_ = 0
with open(out, 'w', encoding='utf-8') as o:
    for batch in f.iter_batches(batch_size=2000, columns=['text']):
        for t in batch.column('text').to_pylist():
            if done >= n: break
            t = ' '.join(t.split())
            if not t: continue
            o.write(t + '\n'); done += 1; bytes_ += len(t.encode('utf-8'))
        if done >= n: break
print({'file': src.split('/')[-1], 'rows_in_file': f.metadata.num_rows, 'articles': done, 'text_bytes': bytes_})
