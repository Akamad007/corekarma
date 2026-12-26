import { defineConfig } from "vite";

export default defineConfig({
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  build: {
    minify: true,
    rolldownOptions: {
      input: "src/unlock.tsx",
      // The Rust-rendered page imports the mount functions by name.
      preserveEntrySignatures: "strict",
      output: { entryFileNames: "client-unlock.js" },
    },
    license: { fileName: "client-unlock.licenses.json" },
  },
});
