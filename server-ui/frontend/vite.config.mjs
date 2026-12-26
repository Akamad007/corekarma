import { defineConfig } from "vite";

export default defineConfig({
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  build: {
    minify: true,
    rolldownOptions: {
      input: "src/signin.tsx",
      // The Rust-rendered page imports the mount functions by name.
      preserveEntrySignatures: "strict",
      output: { entryFileNames: "server-signin.js" },
    },
    license: { fileName: "server-signin.licenses.json" },
  },
});
