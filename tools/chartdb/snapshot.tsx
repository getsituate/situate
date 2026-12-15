import React, { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { StorageProvider } from "@/context/storage-context/storage-provider";
import { useStorage } from "@/hooks/use-storage";
import { loadFromDatabaseMetadata } from "@/lib/data/import-metadata/import";
import { loadDatabaseMetadata } from "@/lib/data/import-metadata/metadata-types/database-metadata";
import { DatabaseType } from "@/lib/domain/database-type";

function Snapshot() {
  const { addDiagram } = useStorage();
  const navigate = useNavigate();
  const started = useRef(false);
  const [message, setMessage] = useState(
    "Loading the local PostgreSQL schema…",
  );
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    async function open() {
      const response = await fetch("/schema.json");
      if (!response.ok) throw new Error();
      const diagram = await loadFromDatabaseMetadata({
        databaseType: DatabaseType.POSTGRESQL,
        databaseMetadata: loadDatabaseMetadata(await response.text()),
      });
      await addDiagram({ diagram });
      navigate(`/diagrams/${diagram.id}`, { replace: true });
    }
    open().catch(() =>
      setMessage(
        "Could not import the schema. Restart ChartDB in the development terminal.",
      ),
    );
  }, [addDiagram, navigate]);
  return <p>{message}</p>;
}

export function Component() {
  return (
    <StorageProvider>
      <Snapshot />
    </StorageProvider>
  );
}
