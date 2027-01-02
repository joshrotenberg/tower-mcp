export default {
  preflight: true,
  include: ["./src/**/*.{js,jsx}"],
  outdir: "styled-system",
  patterns: {
    extend: {
      box: {
        description: "A padded box",
        properties: { pad: { type: "string" } },
        transform(props) {
          return { padding: props.pad };
        },
      },
    },
  },
  theme: {
    extend: {
      tokens: { colors: { brand: { value: "#0055ff" } } },
      semanticTokens: { colors: { accent: { value: { base: "{colors.brand}", _dark: "{colors.blue.300}" } } } },
      keyframes: { wiggle: { "0%": { transform: "rotate(-3deg)" }, "100%": { transform: "rotate(3deg)" } } },
      textStyles: { heading: { value: { fontSize: "2xl", fontWeight: "bold" } } },
      layerStyles: { card: { value: { background: "white", borderRadius: "md" } } },
      animationStyles: { wobble: { value: { animationName: "wiggle", animationDuration: "1s" } } },
      recipes: {
        button: {
          className: "button",
          description: "A button",
          base: { display: "inline-flex" },
          variants: { size: { sm: { padding: "2" }, lg: { padding: "4" } } },
          defaultVariants: { size: "sm" },
        },
      },
    },
  },
};
