import { createRoot } from 'react-dom/client';
import '../src/styles.css';
import { App } from './App';

const container = document.getElementById('root');
if (!container) {
  throw new Error('Bit-Fast: #root is missing from the page');
}

createRoot(container).render(<App />);
