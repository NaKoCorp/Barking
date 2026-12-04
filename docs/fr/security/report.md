---
title: Signaler une faille
description: Comment signaler une faille de sécurité de Barking en privé, ce qui entre dans le périmètre, et ce qui se passe ensuite.
---

Vous avez trouvé une faille dans Barking ? Signalez-la en privé, pour qu'elle soit corrigée avant d'être rendue publique. La politique elle-même se trouve dans [SECURITY.md](../../../SECURITY.md), à la racine du dépôt ; cette page la résume.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Les signalements sont les bienvenus : ils préparent l'audit qui doit précéder tout usage plus large.

## Comment signaler

N'ouvrez pas d'issue publique. Passez par le signalement privé de vulnérabilités de GitHub :

1. **Ouvrez l'onglet Security.** Rendez-vous dans l'[onglet Security](https://github.com/NaKoCorp/Barking/security) du dépôt.
2. **Cliquez sur Report a vulnerability.** Décrivez le problème, comment le reproduire, et son impact.

Vous devriez recevoir une réponse sous une semaine. Une fois le correctif prêt, le signalement est publié sous forme d'avis de sécurité GitHub, en vous citant, sauf si vous préférez rester anonyme.

## Dans le périmètre

Tout ce que contient le dépôt, en particulier :

- **le protocole et sa cryptographie** (`barking-core`, `barking-packet`, `barking-proto`) : confidentialité, authentification, fuites de métadonnées ;
- **les nœuds et le relais de push** (`barking-node`, `barking-dht`, `barking-push`) : plantages à distance, épuisement des ressources, moyens de relier une boîte aux lettres à une personne ;
- **les clients** (`barking-cli`, `barking-net`, `barking-ffi`, l'app iOS dans `apple/`) : stockage local, gestion des clés ;
- **la chaîne de release** : compilations reproductibles et attestations de provenance GitHub (`scripts/`, `.github/workflows/`).

## Hors périmètre

- Les failles qui supposent un appareil déjà compromis.
- Le déni de service par simple volume contre un nœud isolé.

## Versions prises en charge

Seules la branche `main` et la dernière release sont prises en charge.

## Voir aussi

- [Sécurité](index.md) : le modèle de menace, et ce que l'on sait ne pas encore protéger.
- [Vérifier une release](verify.md) : savoir d'où vient un binaire.
