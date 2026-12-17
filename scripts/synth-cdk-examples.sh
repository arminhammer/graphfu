#!/usr/bin/env bash
set -euo pipefail

examples_ref=185d0d39d9f94c4c02ba5345c1d88c6900cf246c
cdk_lib=2.262.1

root=$(cd "$(dirname "$0")/.." && pwd)
dest=$(realpath -m "${1:-$root/fixtures/cloudformation}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

git clone -q --filter=blob:none --sparse https://github.com/aws-samples/aws-cdk-examples.git "$work/repo"
git -C "$work/repo" sparse-checkout set typescript
git -C "$work/repo" checkout -q "$examples_ref"
ts=$work/repo/typescript

echo '{"name":"shared","private":true}' > "$ts/package.json"
(cd "$ts" && npm install --no-audit --no-fund --loglevel=error --legacy-peer-deps \
    "aws-cdk-lib@$cdk_lib" constructs aws-cdk tsx typescript @types/node @types/aws-lambda \
    source-map-support dotenv esbuild cdk-nag @aws-appsync/utils @cdklabs/cdk-amazonmq \
    "@aws-cdk/aws-neptune-alpha@$cdk_lib-alpha.0" \
    "@aws-cdk/aws-route53resolver-alpha@$cdk_lib-alpha.0" \
    "@aws-cdk/aws-lambda-python-alpha@$cdk_lib-alpha.0" \
    @aws-solutions-constructs/aws-dynamodbstreams-lambda)

synth() {
    local name=$1 app out="$work/out/$1"
    cd "$ts/$name"
    app=$(node -e "console.log((require('./cdk.json').app||'').replace(/^npx tsc( -p [^ ]+)? && /,''))")
    mkdir -p "$out"
    if CDK_DEFAULT_ACCOUNT=123456789012 CDK_DEFAULT_REGION=us-east-1 PATH="$ts/node_modules/.bin:$PATH" \
        timeout 300 cdk synth -q --no-staging --no-version-reporting -a "$app" -o "$out" \
        >"$out.log" 2>&1; then
        echo "ok   $name"
    else
        echo "skip $name: $(grep -m1 -E 'ERROR|Error' "$out.log" | cut -c1-120)"
    fi
}
export -f synth
export ts work

for dir in "$ts"/*/; do
    name=$(basename "$dir")
    case "$name" in node_modules|secrets-manager-rotation) continue ;; esac
    [ -f "$dir/cdk.json" ] && echo "$name"
done | xargs -P4 -I{} bash -c 'synth {}' | sort

rm -rf "$dest"
for out in "$work"/out/*/; do
    name=$(basename "$out")
    [ -f "$out/manifest.json" ] && ! grep -q "missing-context\|MissingContext" "$out/manifest.json" || continue
    [ -f "$work/out/$name.log" ] && grep -q '^ERROR\|Error:' "$work/out/$name.log" && continue
    mkdir -p "$dest/$name"
    cp "$out"/*.template.json "$dest/$name/"
done
echo "templates: $(find "$dest" -name '*.template.json' | wc -l) in $dest"
