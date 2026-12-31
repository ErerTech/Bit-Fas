/** @type {import('tailwindcss').Config} */
module.exports = {
  content: [
    './index.html',
    './mobile/index.html',
    './src/**/*.{ts,tsx}',
    './mobile/**/*.{ts,tsx}',
  ],
  theme: {
    extend: {
      colors: {
        ink: {
          50: '#f6f7f9',
          100: '#eceef2',
          200: '#d5dae3',
          300: '#b0b9c9',
          400: '#8494aa',
          500: '#64758e',
          600: '#4f5e75',
          700: '#414d5f',
          800: '#394251',
          900: '#0b1220',
        },
        brand: {
          50: '#eefbf4',
          100: '#d5f5e3',
          200: '#aeeacb',
          300: '#78d8ab',
          400: '#40bf87',
          500: '#1da36c',
          600: '#108356',
          700: '#0d6846',
          800: '#0d5339',
          900: '#0b4430',
        },
      },
      fontFamily: {
        sans: [
          'ui-sans-serif',
          'system-ui',
          '-apple-system',
          'Segoe UI',
          'Roboto',
          'Helvetica Neue',
          'Arial',
          'sans-serif',
        ],
        mono: ['ui-monospace', 'SFMono-Regular', 'Menlo', 'Consolas', 'monospace'],
      },
    },
  },
  plugins: [],
};
