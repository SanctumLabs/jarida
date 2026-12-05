#!/bin/sh
# Runs inside Ministack once it is ready (Ministack runs everything in /etc/localstack/init/ready.d).
# Creates the Newsletter image bucket and lets anyone download its objects, like a CDN in front of
# it; uploads stay signed. Keep BUCKET in step with `storage.bucket` in configuration/.
set -eu

BUCKET="${JARIDA_MEDIA_BUCKET:-jarida-media}"
ENDPOINT="http://localhost:${GATEWAY_PORT:-4566}"

aws --endpoint-url "$ENDPOINT" s3api create-bucket --bucket "$BUCKET" \
  --create-bucket-configuration "LocationConstraint=${MINISTACK_REGION:-eu-west-1}" >/dev/null 2>&1 || true

aws --endpoint-url "$ENDPOINT" s3api put-bucket-policy --bucket "$BUCKET" --policy "{
  \"Version\": \"2012-10-17\",
  \"Statement\": [{
    \"Effect\": \"Allow\",
    \"Principal\": \"*\",
    \"Action\": \"s3:GetObject\",
    \"Resource\": \"arn:aws:s3:::$BUCKET/*\"
  }]
}"
echo "Bucket $BUCKET is ready"
