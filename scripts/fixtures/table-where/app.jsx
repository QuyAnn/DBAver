// SPDX-License-Identifier: Apache-2.0

import { useState } from 'react';
import { createRoot } from 'react-dom/client';
import '/src/index.css';
import '/src/i18n';
import { TableBrowser } from '/src/components/Browser/TableBrowser';
import { TooltipProvider } from '/src/components/ui/tooltip';

const namespace = { database: 'fixture', schema: 'TEST' };

function Fixture() {
  const [table, setTable] = useState('ITEMS');
  return (
    <main className="h-dvh p-4">
      <button type="button" onClick={() => setTable('OTHER')}>
        Switch table
      </button>
      <div className="h-[calc(100%-2rem)]">
        <TableBrowser
          sessionId="fixture"
          namespace={namespace}
          tableName={table}
          driver="sqlite"
          readOnly
          onClose={() => {}}
        />
      </div>
    </main>
  );
}

createRoot(document.getElementById('root')).render(
  <TooltipProvider>
    <Fixture />
  </TooltipProvider>
);
