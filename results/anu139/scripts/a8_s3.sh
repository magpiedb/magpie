# a8_s3.sh <new binary> <tag>: a bucket (local MinIO) that 0.1.0 wrote, opened by the new code, and back.
NEW=$1 TAG=$2; cd /tmp/rel-bar; OLD=srv010/magpie-server-0.1.0-macos-arm64/magpie-server; W=/tmp/rel-bar/work-s3-$TAG; L=~/magpie-work-notes/2026-12-12/release-bar/a8-s3-$TAG.log
rm -rf $W; mkdir -p $W/minio; : > $L
say() { echo "$(date +%T) $*" | tee -a $L; }
stopit() { kill $1; while kill -0 $1 2>/dev/null; do sleep .1; done; }
export MINIO_ROOT_USER=local-test MINIO_ROOT_PASSWORD=local-test-only AWS_ACCESS_KEY_ID=local-test AWS_SECRET_ACCESS_KEY=local-test-only AWS_REGION=us-east-1 AWS_EC2_METADATA_DISABLED=true AWS_CONFIG_FILE=/dev/null AWS_SHARED_CREDENTIALS_FILE=/dev/null; unset AWS_PROFILE AWS_SESSION_TOKEN
~/magpie-work-notes/2026-12-04/minio-bin/minio/2025-10-15T17-29-55Z/bin/minio server $W/minio --address 127.0.0.1:29000 --console-address 127.0.0.1:29001 > $W/minio.log 2>&1 & M=$!
for i in $(seq 50); do curl -s -o /dev/null http://127.0.0.1:29000/minio/health/live && break; sleep .2; done
aws --endpoint-url http://127.0.0.1:29000 s3api create-bucket --bucket rel > /dev/null; say "bucket, exit $?"
F=(--mask data/mask.json --prices data/prices.json --durability os)
S=(--s3 s3://rel/a --s3-endpoint http://127.0.0.1:29000)
ask() { python3 -I scripts/drv_http.py http://127.0.0.1:24760 - $1 $W/$2.jsonl; say "$2: asked, exit $?"; SHOW=0 python3 -I scripts/cmp.py $1 $3 $W/$2.jsonl --http --more | cut -c1-110 | tee -a $L; }
P=$(bash scripts/srv.sh $OLD $W/1.log 24760 --dir $W/d1 $S --s3-upload-interval 1s $F); python3 -I scripts/drv_http.py http://127.0.0.1:24760 - data/otlp.jsonl $W/w1.jsonl; say "0.1.0 writes, exit $?"
python3 -I scripts/drv_http.py http://127.0.0.1:24760 - data/queries.jsonl $W/ref.jsonl; say "0.1.0 answers, exit $?"; stopit $P; tail -2 $W/1.log >> $L
P=$(bash scripts/srv.sh $NEW $W/2.log 24760 --read-only $S --cache-dir $W/c2); ask data/queries.jsonl new-reader-of-a-0.1.0-bucket $W/ref.jsonl; stopit $P
P=$(bash scripts/srv.sh $NEW $W/3.log 24760 --dir $W/d3 $S --s3-take-over --s3-upload-interval 1s $F --no-builtin-prices); ask data/queries.jsonl new-writer-from-a-0.1.0-bucket $W/ref.jsonl
python3 -I scripts/drv_http.py http://127.0.0.1:24760 - data/more-otlp.jsonl $W/w3.jsonl; say "the new code writes more, exit $?"
python3 -I scripts/drv_http.py http://127.0.0.1:24760 - data/more-queries.jsonl $W/more-new.jsonl; stopit $P; tail -2 $W/3.log >> $L
P=$(bash scripts/srv.sh $OLD $W/4.log 24760 --read-only $S --cache-dir $W/c4); ask data/more-queries.jsonl back-0.1.0-reader-of-a-new-bucket $W/more-new.jsonl; stopit $P
P=$(bash scripts/srv.sh $OLD $W/5.log 24760 --dir $W/d5 $S --s3-take-over --s3-upload-interval 1s $F); ask data/more-queries.jsonl back-0.1.0-writer-from-a-new-bucket $W/more-new.jsonl; stopit $P
head -2 $W/[2345].log | cut -c1-300 >> $L; stopit $M; say done
