// Compile the jobs on stdin with the unpacked `solc` npm package in SOLC_DIR.
const { join, resolve } = require("node:path");
const module_ = require(join(resolve(process.env.SOLC_DIR), "soljson.js"));
const compile = module_.cwrap("solidity_compile", "string", ["string", "number", "number"]);
const jobs = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
const outputs = jobs.map(({ source, settings }) => {
  const input = {
    language: "Solidity",
    sources: { "a.sol": { content: source } },
    settings: { ...settings, evmVersion: "cancun", outputSelection: { "*": { "*": ["evm.deployedBytecode.object"] } } },
  };
  const result = JSON.parse(compile(JSON.stringify(input), 0, 0));
  const failure = (result.errors ?? []).find((e) => e.severity === "error");
  if (failure) throw new Error(failure.formattedMessage);
  return Object.values(result.contracts["a.sol"])[0].evm.deployedBytecode.object;
});
process.stdout.write(JSON.stringify(outputs));
